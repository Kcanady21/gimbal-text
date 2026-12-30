# Closing a tile, closing under a dialog, and recovery copies (Dec 30, 2026)

The review for `leaks.md` found six older faults. Kyle: "Fix those two first", the crash and the window that closes without asking. Both were in 0.1.5, and both were tried on the released code before the fix **[observed]**.

## The crash, and copies that were never made
A changed file gets a recovery copy once nobody has typed for 2 seconds. The next start after a crash brings it back.

- **The timer looked for the tile that was typed in**, but its id was kept with the document. With that tile closed and the file still open in another one, no copy was made, and the next edit tried to remove a timer that was gone: the app aborted. The timer looks for the document now.
- **The first change after a save got no copy.** GTK marks a text as changed only after our handler has run, so one paste, or one key, wasn't covered until the next one. The timer now decides when its time is up.
- **Saving one file took the copy of whichever file showed.** `tab_changed` removed the current tab's copy, although another document had been saved. An unsaved file in front lost its copy until its next change. `document_changed` removes the copy of the document it is about.

- **Text thrown away with the last tab came back.** Ctrl+W and Discard on the only tab left its copy, and the next start opened it as recovered.
- **Logging out lost the last words.** Nobody is asked then, because the copies keep the text, but what was typed in the last 2 seconds wasn't in them. `keep_copies` writes what is still waiting.

## The window that closed without asking
`proceed_close` marked the window as closing and called `close()`. With a dialog open, libadwaita closes only the dialog and stops there. The window stayed, still marked, and closed the next time without a question. It happened with Ctrl+W on the last tab, with Discard over Settings, and when another session was opened from under Settings.

- `close_dialogs` closes what is open over the window first. A question among them counts as cancelled.
- A window that is still there after `close()` isn't marked as closing any more, whatever kept it.
- **Text typed while Save All was still running** went without a question, for example in one file while another one waited for the password. Now it asks again, also before a group, a project or a session goes.
- With the desktop's title bar, Settings is a window of its own. It stayed behind when its window closed, and kept that window in memory. It goes along now, with whatever is open over it.
- **Opening another session.** Choosing it twice gave a window two questions, and the one that was cancelled let the old session be saved without its windows. A window that was closed meanwhile was still asked, out of sight, and the switch never came. And cancelling a file dialog in between stopped the saving of sessions until the next start (number 3 in `leaks.md`). Saving is now held only while the windows close.
- **What changes for the user:** Ctrl+W on the only tab while Settings is open closes the window. Before, only Settings closed.
- Closing waits 0.5 s less: the language servers were told twice.

## Tests
`window/close_tests.rs`. Each failed before its fix, and with each part of the fix taken out again, one of them fails. Tests have a recovery store of their own now. Without that they wrote into the real one, and the app would have opened their text at its next start.

The review read this change, too. It found no fault in it that 0.1.5 doesn't have, except a test that couldn't work on the Broadway display. Of the older faults it found, those that close without asking or lose text on the way are fixed above.

## Still open
All of these are in 0.1.5 as well. Only the first was tried, the others are **[read]**:
1. **Quit with several windows keeps only the last one** for the next start **[observed]**: two windows, Ctrl+Q, and the session file has one. Each window that closes saves the session without itself. No text is lost, but the other window's files, tabs and splits have to be opened again. Quit should ask first, save once, and close then, as a session switch does.
2. **The document's file is watched for one tile** (number 4 in `leaks.md`). With that tile closed, changes by other programs go unnoticed in the other one.
3. **Closing the tile that started a load or a save** while that is still running leaves the document marked as loading, or its file unwatched. A document marked as loading gets no recovery copies.
4. **Reload on a changed file** leaves the copy of the text that was thrown away. If nothing is typed or saved after that, the next start brings it back.
5. **Discard All, then Cancel in another window:** the first window's text stays open, but without a copy until the next change.
6. **Find in Files** can take gigabytes with one very long line (number 5 in `leaks.md`).
7. **Save All with a preview focused** doesn't bring the first tab forward when its file changed on disk (number 6 in `leaks.md`).
8. **Cancel in a file dialog** may show "Cannot save the file: Dismissed by user".
