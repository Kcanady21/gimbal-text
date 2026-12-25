# Markdown rendered in its own viewport (Dec 24, 2026)

Kyle: "update Gimbal Text so that it has a toggle to render .md files in the
viewports". Built by Claude on 0.1.3 (49af419).

M2f's preview (`markdown.preview`, Ctrl+Shift+M) opens a second tile beside the
document. This adds the other half: the page takes the editor's place.

## What it does

- **`markdown.render`, default Ctrl+Shift+V**, flips the focused viewport
  between a Markdown file's source and its page. No tile or tab is added, and
  each viewport has its own state, so one tile can show the source of a file
  and another its page.
- **Where the toggle is:** an eye (show the page) or a pencil (back to the
  source). An unsplit viewport has it at the right of the header; in a split,
  each Markdown tile has it in its own bar and the header's hides. Also in ☰,
  the tile's right-click menu and Settings → Shortcuts. Files that aren't
  Markdown don't have it.
- **The place is kept both ways.** The page opens at the editor's top line; the
  editor goes to the block the page was scrolled to. An unscrolled page leaves
  the editor exactly where it was. The cursor never moves.
- **Nothing is edited out of sight.** Commands that work on the text
  (`gt-core` `command::acts_on_text`: find, replace, go to line, cursors,
  language-server requests), search results, Problems rows and `file:line`
  bring the source back first. An Outline row scrolls the page instead.
- **A link to another `.md`** opens it rendered, if it wasn't open already.
- **Sessions** save it as `rendered_line`, the source line at the top of the
  page. A tab that isn't on screen makes its page when it is first shown,
  because a page costs a WebKit process. 0.1.3 reads only the keys it knows, so
  it should ignore this one **[inferred]**.
- **After Save As or a rename** the page follows the new path; a file that is no
  longer Markdown goes back to its source.

## How

- `Tab::pane` is a `GtkStack` holding the editor's scroller and, while
  rendered, the page. Tiles and the single view hold the pane, not the scroller.
- `PreviewTile::in_place` is M2f's page without the scroll sync. A `UserScript`
  in its own world ("gimbal") reports the top line as the reader scrolls. The
  page's own scripts stay off and the CSP is unchanged.
  `webkit6-0.6.1:src/auto/user_script.rs:43`,
  `src/auto/user_content_manager.rs:62,164` **[read]**.
- The page is see-through, like the editor, unless reading colours give it a
  fixed background.

## Found on the way

- **A click could blank the page.** **[observed]** With no OpenGL (Broadway),
  WebKitGTK 2.54.3 paints in software, and a click on a see-through page wiped it
  until the next repaint. An opaque page was fine, and so was Wayland with a
  real pointer click. The page is therefore opaque when `gdk_display_prepare_gl`
  fails; the same click no longer blanks it.
- **An editor that hasn't been laid out yet** answered "last line" for its top
  line. An unscrolled editor is at line 1. M2f's preview used the same reading,
  so it should no longer open at the end of a file just loaded **[inferred]**.
- **An open task showed a bullet inside its box**, also in M2f's preview. Fixed
  in the shared page style.
- **ammonia 4.2.5 → 4.2.7** (own commit): `cargo deny` fails on a new advisory.
  Gimbal Text wasn't exposed; it needs `math` and `set` allowed, and they aren't.

## Verified

- **[observed]** The five steps of `scripts/check.sh`, run side by side (the
  UI tests over three private displays): fmt, clippy, 409 core and helper tests,
  278 UI tests listed (272 passed, 6 ignored), release build, `cargo deny`.
  8 new UI tests in `window/render_tests.rs` run a real WebKit page.
- **[observed]** Release build on a private headless Mango: source, page, split,
  restart with the page restored, Light on Gray and Dark on White; pointer clicks
  on the header's and a tile's toggle, on the page and on a link. The page shows
  about 0.1 s after the toggle.
- **[observed]** Broadway: the toggle, the wheel, Page Down, an Outline row, and
  the shortcut from inside the page. The browser tool can't send Ctrl+Shift+V, so
  that ran with Ctrl+Shift+Y set in a scratch config.

## Needs a hand test

- Ctrl+Shift+V itself, from the editor and from inside the page.
- The page over the real wallpaper and blur, at the usual opacity.

## Released

**Released Dec 24, 2026 as 0.1.4** (Kyle: "Release 0.1.4"): tag at `46610fb`, gimbal-nix
main = stable = `5b34268`, cache `1e7d121` (15 paths, verified). On the release version: 681 tests
passed, none failed, 6 ignored; fmt, clippy, the release build and `cargo deny` passed.
Kyle's whole system built and all 26 gimbal-nix checks passed before `stable` moved. The
Nix-built package was run on a private display, and the toggle works in it.
