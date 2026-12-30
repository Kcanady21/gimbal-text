# What is closed is freed (Dec 30, 2026)

Kyle saw Gimbal Text hold 1.3 GB of graphics memory and said "Track it down", then "go ahead and fix all the leaks". All of it was in 0.1.5.

## Why there were leaks at all
Rust frees a thing when its last owner goes. GTK widgets and `Rc`s are counted, and two things that own each other never reach zero. In this app it was always the same mistake: a handler on a widget held that widget, or something the widget is in. `popover.clone()` is a second owner, not a copy. The rule from here on: **a handler holds what it's connected to, and everything above that, with `downgrade()`**, or uses the widget the signal hands it.

## Measured in the app
On a private display with the processor's graphics, one version at a time **[observed]**:

| | 0.1.5 | now |
|---|---|---|
| ten times page and back at 2560x1440, with resizing: WebKit processes left | 10 | 0 |
| the same: graphics memory | 4,581 MB | 85 MB |
| a page and a preview, resized, still open | 4,842 MB | 774 MB |
| both hidden for a minute | they stay | 0 processes, 84 MB |
| RAM after 160 windows opened and closed | 201 MB | 64 MB |
| RAM after Settings was opened and closed 32 times | 127 MB (from 73) | 72 MB (from 72) |

An **open** page can still grow to several hundred MB when it's resized. That's WebKit's own cache.

## What changed
- **Pages.** A page's WebKit process ends with its page: toggled back, tab closed, preview hidden, window closed. One that nobody can see gives its process back after 60 seconds (`REST_AFTER`) and is drawn again at the same line when it's shown, in about 0.12 s.
- **Windows.** A closed window is freed: ☰, Settings, the window buttons, the header and its pills held it.
- **Menus and popovers** are hung on their widget by `popover.rs`, which also takes them off. They go when they close, and close when their widget goes. Go to Line also kept the document's whole text.
- **Hover and signature help** stayed on the first editor they were shown over. After that they showed up over the wrong one, or not at all.
- **A preview alone in its pill** couldn't be closed, and its pill showed something else. ✕ and Close Group closed the first document instead. It now shows, closes, and goes with its document. A pill with only previews closes, too.
- **Language servers.** One stayed running after Save As to another language, after a crash, and when a file was open in two windows. A restarted one stayed in the process list as a zombie. A completion that's never answered no longer holds its window. The number of open documents now belongs to the server's process and goes with it.
- **Tiles.** A closed tile takes its handlers and its extra cursors off the text it shared.
- **Smaller ones:** the Sessions dialog, file tree rows, old colours of a page's code blocks, the tag of a diagnostic on a blank line (it also lost its underline for good), the blur objects of a window, records of servers that are gone.

## Traps found on the way
- `gtk_text_view_dispose` never ends while an unknown popover hangs on the view (GTK 4.22.4 and 4.24.1): the app freezes and floods its log. `GimbalView::dispose` takes ours off first. GTK has two plain popovers of its own there (magnifier, touch bubble), which must stay, so ours carry a mark.
- A popover on a widget that isn't in the window crashes GTK. The header makes its pills again all the time, so `pop_up`, hover, signature help and Go to Line check first.
- A WebKit process that starts for a view on screen, before the view has its size or while the size changes, draws one frame and stops (WebKitGTK 2.54.3). The page shows, but never hears of scrolling. So the view goes into the window just after its process was asked for.
- A question to a WebKit process that's still starting may never be answered, and it holds the view.
- `gtk_window_destroy` doesn't run dispose. A test that closes a window has to use `close()`, as the ✕ does.
- GtkSourceView 5.22.0 never frees the two scroll adjustments of a view. Ours take their handlers off, so nothing hangs on them.
- A text's words can be registered with one suggestion provider only. Each view had its own, so the second view never got any.

## Checked
- `window/leak_tests.rs` holds something weakly, closes it, and waits for it to go. With each fix taken out again, one at a time, a test fails (66 cases). Not covered: the guard in `sync_scroll` against asking a page that is starting, which no test could provoke, and the handler on GTK's settings and the blur objects, which are only read.
- Two independent reviews by reading, each checked by a second reader. The first found mistakes in the fixes themselves, two of them possible crashes, and five more leaks. The second found six more slips, most of them about who has the keyboard after a page wakes. All are fixed.
- `scripts/check.sh`: 736 tests passed, 6 are only run by hand, as before. The leak and page tests nine more times on three displays at once.

## Not checked
- On Kyle's own cards and desktop. A click on a web link in a page.
- Taking down the blur objects where the compositor offers blur. Mango doesn't offer `ext_background_effect_manager_v1`, so there only the way out without blur runs. That ran in the app with five windows, without an error **[observed]**.
- **On the test display a page sometimes stays empty** after its tile was rebuilt or a tab was switched, in 0.1.5 and now alike, at the same steps. Not looked into. If it's ever seen on a real desktop, it's a fault of its own.

## Found by the review, not part of this
These are older faults, not leaks. The first two were tried on the released code **[observed]**, the others are **[read]**. The first three are fixed since, see `closing-and-recovery.md`, which also has the list of what is still open:
1. **Crash:** type in a file that's open in two tiles, close the tile you typed in within 2 seconds, wait, and type on in the other. The app aborts (`schedule_recovery` keeps a dead timer).
2. **Unsaved text without a question:** Ctrl+W on the only tab while Settings is open closes Settings, not the window, but marks the window as closing. From then on ✕ closes it without asking. The text is still in the recovery copy.
3. **Sessions stop being saved** after switching the session, choosing Save All and then cancelling the file dialog.
4. **Changes by other programs aren't noticed** in a file whose first tile was closed while another stays.
5. **Find in Files** keeps a copy of the whole line for every match. One very long line with thousands of matches can take gigabytes.
6. **Save All with a preview focused** doesn't bring forward the first tab when its file changed on disk.
