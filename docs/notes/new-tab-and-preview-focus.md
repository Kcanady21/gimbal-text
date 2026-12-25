# Two fixes after 0.1.4 (Dec 25, 2026)

**The + button opened a pane.** With a split showing, +, Ctrl+T and New Tab put an empty editor into the split. Kyle: "clicking the plus button … doesn't create a new tab it just adds a new pane in the current display group". They open a tab of its own now, next to the one that shows. A file opened from a split still joins the split (Kyle, Dec 1). `push_tab_in` takes a `TabPlace` in place of a yes/no. **[observed]**

**The keyboard could not reach a Markdown preview.** Focusing the next pane moved the model to the preview, and `set_active(active)` moved it straight back to an editor: a preview has no place in `tabs`. `show_focused` goes by the model instead, at the 15 places that did this. **[observed]**

## Checked
- `a_new_tab_is_a_tab_even_while_a_split_shows` and `the_keyboard_reaches_a_preview_tile`. Each fails without its fix.
- `scripts/check.sh` passed twice in a row, on a private display.

## Kyle can try
- Split two tabs, click +: a third tab opens, and the split keeps its two panes.
- Open a Markdown file with its preview (Ctrl+Shift+M). Ctrl+Alt+PageDown goes to the preview, and the arrow keys scroll it.

## The terminal
A terminal pane was tried here first (M5a). It became an app of its own the same day: `../gimbal-terminal`. The try-out is kept on the local branch `m5a-terminal` until Kyle says it can go.
