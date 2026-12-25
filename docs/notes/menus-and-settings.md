# Three small faults, found while building Gimbal Terminal (Dec 25, 2026)

**Settings hid the whole window behind it.** A dialog's own node is as large as the window, and the stylesheet gave it a background. The rule is gone from Settings and from the saved sessions list: the sheet inside has its own. **[observed]**

**A closed menu left the keyboard on a button.** GTK gives it to what the menu hangs on (`gtk-4.22.4/gtk/gtkpopover.c:2420`), or to the first button in the window (`gtkwindow.c:4899`). After ☰ and Escape, the next space opened ☰ again. After a tab's right-click menu and Escape, **the next space closed that tab** (seen in 0.1.4). `EditorWindow::pop_up` opens these menus now, and gives the keyboard back to what had it. The buttons in the header and on the panes no longer take it when they're clicked. **[observed]**

**"Add to Group" moved the wrong tab.** From another tab's right-click menu, it moved the tab that was showing. It goes to the clicked tab first now. **[observed]**

## Checked
- `the_keyboard_returns_to_the_editor_after_a_menu`, `add_to_group_moves_the_pill_that_was_clicked`, and the stylesheet's test.
- `scripts/check.sh` passed twice in a row, on a private display.
- In the real app on a private display, with typed keys and clicks: each of the three, and ☰ → Settings.

## Kyle can try
- Open Settings: the window shows behind it.
- Click ☰, press Escape, press space: a space is typed.
- With three tabs, right-click the first while the third shows → Add to Group → the second.

## For later
In the sidebar, closing a row's menu still leaves the keyboard on that row, as in a file list. Nothing there is closed or deleted by a space.
