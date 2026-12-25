// SPDX-License-Identifier: GPL-3.0-or-later
//! The command registry: the one catalogue of named actions.
//!
//! Nothing here performs an action. Menus, buttons and shortcuts build an
//! [`Invocation`] and validate it here; the UI's dispatcher does the work.
//! M2's keybinding editor reads the same list, and every later feature adds
//! its command here first.

use std::fmt;

/// Something that can call a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Ui,
    Hotkey,
}

impl Caller {
    pub fn as_str(self) -> &'static str {
        match self {
            Caller::Ui => "Ui",
            Caller::Hotkey => "Hotkey",
        }
    }
}

impl fmt::Display for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The type and bounds of one argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArgKind {
    /// An integer in an inclusive range.
    Number {
        min: i64,
        max: i64,
    },
    /// A decimal number in an inclusive range. Opacity uses this so the
    /// command's value reads as the config's own 0.50–1.00.
    Decimal {
        min: f64,
        max: f64,
    },
    /// A non-empty string.
    Text,
    Bool,
    /// One of a fixed list, matched exactly.
    Choice(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    pub required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub args: &'static [ArgSpec],
}

const TAB_INDEX: ArgKind = ArgKind::Number { min: 0, max: 999 };
/// A line or character offset in a file. Search offsets are characters, not
/// bytes, the same unit the find-in-files rows carry.
const TEXT_INDEX: ArgKind = ArgKind::Number {
    min: 0,
    max: 1_000_000_000,
};
const LINE_ENDINGS: &[&str] = &["lf", "crlf", "cr"];
/// The window opacity, in the config's own range.
const OPACITY: ArgKind = ArgKind::Decimal {
    min: 0.50,
    max: 1.00,
};
/// `reading_colors`' three values, in menu order.
const READING_COLORS: &[&str] = crate::config::READING_COLORS;

/// Every command M1c knows. The UI may only call these.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "app.quit",
        summary: "Quit Gimbal Text.",
        args: &[],
    },
    CommandSpec {
        name: "app.settings",
        summary: "Open Settings.",
        args: &[],
    },
    CommandSpec {
        name: "shortcut.set",
        summary: "Bind an accelerator to a command, taking it from any command that has it.",
        args: &[
            ArgSpec {
                name: "accelerator",
                kind: ArgKind::Text,
                required: true,
            },
            ArgSpec {
                name: "command",
                kind: ArgKind::Text,
                required: true,
            },
        ],
    },
    CommandSpec {
        name: "shortcut.remove",
        summary: "Remove one accelerator from whichever command has it.",
        args: &[ArgSpec {
            name: "accelerator",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "shortcut.reset",
        summary: "Restore one command's default shortcuts.",
        args: &[ArgSpec {
            name: "command",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "shortcut.reset-all",
        summary: "Restore every bindable command's default shortcuts.",
        args: &[],
    },
    CommandSpec {
        name: "window.new",
        summary: "Open a new window.",
        args: &[],
    },
    CommandSpec {
        name: "session.save-as",
        summary: "Copy the working session to a new name and switch to it.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "session.open",
        summary: "Switch to another named session.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "session.rename",
        summary: "Rename a session; `from` names a session other than the one in use.",
        args: &[
            ArgSpec {
                name: "name",
                kind: ArgKind::Text,
                required: true,
            },
            ArgSpec {
                name: "from",
                kind: ArgKind::Text,
                required: false,
            },
        ],
    },
    CommandSpec {
        name: "session.delete",
        summary: "Delete a named session.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "session.manage",
        summary: "Open the session picker.",
        args: &[],
    },
    CommandSpec {
        name: "file.open",
        summary: "Open a file.",
        args: &[],
    },
    CommandSpec {
        name: "file.open-path",
        summary: "Open a file at a known path.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "project.open",
        summary: "Open a folder as the window's project.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "project.open-dialog",
        summary: "Choose a folder to open as the project.",
        args: &[],
    },
    CommandSpec {
        name: "project.close",
        summary: "Close the window's project folder.",
        args: &[],
    },
    CommandSpec {
        name: "project.reveal-active-file",
        summary: "Show the active file in the sidebar tree.",
        args: &[],
    },
    CommandSpec {
        name: "view.sidebar",
        summary: "Toggle the project sidebar.",
        args: &[],
    },
    CommandSpec {
        name: "view.focus-sidebar",
        summary: "Move focus to the project sidebar.",
        args: &[],
    },
    CommandSpec {
        name: "view.show-ignored",
        summary: "Toggle showing files that .gitignore hides.",
        args: &[],
    },
    CommandSpec {
        name: "tree.open",
        summary: "Open a tree item: a file as a tab, a folder expanded or collapsed.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.open-new-window",
        summary: "Open a tree file in a new window.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.copy-path",
        summary: "Copy a tree item's path to the clipboard.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.show-in-files",
        summary: "Show a tree item in Gimbal Files.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.new-file",
        summary: "Create a file in a tree folder.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.new-folder",
        summary: "Create a folder in a tree folder.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.rename",
        summary: "Rename a tree item.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tree.trash",
        summary: "Move a tree item to the trash.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "file.save",
        summary: "Save the current file.",
        args: &[],
    },
    CommandSpec {
        name: "file.save-as",
        summary: "Save the current file under another name.",
        args: &[],
    },
    CommandSpec {
        name: "file.save-all",
        summary: "Save every modified tab in this window.",
        args: &[],
    },
    CommandSpec {
        name: "file.save-as-admin",
        summary: "Save the current file with administrator rights.",
        args: &[],
    },
    CommandSpec {
        name: "file.open-as-admin",
        summary: "Open the current file with administrator rights.",
        args: &[],
    },
    CommandSpec {
        name: "file.reload",
        summary: "Reload the current file from disk.",
        args: &[],
    },
    CommandSpec {
        name: "file.keep-mine",
        summary: "Keep the buffer when the file changed on disk.",
        args: &[],
    },
    CommandSpec {
        name: "file.dismiss-notice",
        summary: "Dismiss the current tab's notice.",
        args: &[],
    },
    CommandSpec {
        name: "file.line-ending",
        summary: "Choose the line ending to save with.",
        args: &[ArgSpec {
            name: "ending",
            kind: ArgKind::Choice(LINE_ENDINGS),
            required: true,
        }],
    },
    CommandSpec {
        name: "file.reopen-encoding",
        summary: "Reopen the file with a chosen encoding.",
        args: &[ArgSpec {
            name: "encoding",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "tab.new",
        summary: "Open a new tab.",
        args: &[],
    },
    CommandSpec {
        name: "tab.close",
        summary: "Close the current tab.",
        args: &[],
    },
    CommandSpec {
        name: "tab.close-discard",
        summary: "Close the current tab without saving.",
        args: &[],
    },
    CommandSpec {
        name: "tab.save-and-close",
        summary: "Save the current tab, then close it.",
        args: &[],
    },
    CommandSpec {
        name: "tab.next",
        summary: "Switch to the next tab.",
        args: &[],
    },
    CommandSpec {
        name: "tab.previous",
        summary: "Switch to the previous tab.",
        args: &[],
    },
    CommandSpec {
        name: "tab.move",
        summary: "Move a tab to another position.",
        args: &[
            ArgSpec {
                name: "from",
                kind: TAB_INDEX,
                required: true,
            },
            ArgSpec {
                name: "to",
                kind: TAB_INDEX,
                required: true,
            },
        ],
    },
    CommandSpec {
        name: "markdown.preview",
        summary: "Show or hide a live Markdown preview beside the focused document.",
        args: &[],
    },
    CommandSpec {
        name: "markdown.render",
        summary: "Show the focused Markdown file rendered in its own viewport, or its source again.",
        args: &[],
    },
    CommandSpec {
        name: "tab.open-in-own-tab",
        summary: "Show the focused tile's file as a single pill after the split.",
        args: &[],
    },
    CommandSpec {
        name: "group.split",
        summary: "Make one split group from the selected pills.",
        args: &[],
    },
    CommandSpec {
        name: "group.add-tab",
        summary: "Move the focused tile into another pill, splitting it.",
        args: &[ArgSpec {
            name: "index",
            kind: TAB_INDEX,
            required: true,
        }],
    },
    CommandSpec {
        name: "group.close",
        summary: "Close every tile in the focused split group.",
        args: &[],
    },
    CommandSpec {
        name: "group.rename",
        summary: "Rename the focused split group.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "split.add-column",
        summary: "Add a column at the right end of the split.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-left",
        summary: "Move the focused tile to the previous column.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-right",
        summary: "Move the focused tile to the next column, or a new one at the edge.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-up",
        summary: "Reorder the focused tile up within its column.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-down",
        summary: "Reorder the focused tile down within its column.",
        args: &[],
    },
    CommandSpec {
        name: "split.show-in-new-tile",
        summary: "Show the focused tile's file in a second tile.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-left",
        summary: "Move the focus to the tile on the left.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-right",
        summary: "Move the focus to the tile on the right.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-up",
        summary: "Move the focus to the tile above.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-down",
        summary: "Move the focus to the tile below.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-previous",
        summary: "Move the focus to the previous tile in reading order.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-next",
        summary: "Move the focus to the next tile in reading order.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-up",
        summary: "Increase the interface scale by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-down",
        summary: "Decrease the interface scale by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-reset",
        summary: "Reset the interface scale to 1.00.",
        args: &[],
    },
    CommandSpec {
        name: "view.ui-text-larger",
        summary: "Increase the interface's text size by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.ui-text-smaller",
        summary: "Decrease the interface's text size by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.ui-text-reset",
        summary: "Reset the interface's text size to 1.00.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-zoom-in",
        summary: "Increase the editor's text size.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-zoom-out",
        summary: "Decrease the editor's text size.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-zoom-reset",
        summary: "Reset the editor's text size.",
        args: &[],
    },
    CommandSpec {
        name: "view.split-gap-larger",
        summary: "Increase the gap between split panes by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.split-gap-smaller",
        summary: "Decrease the gap between split panes by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.split-gap-reset",
        summary: "Reset the gap between split panes to 16 px.",
        args: &[],
    },
    CommandSpec {
        name: "view.set-opacity",
        summary: "Set the window opacity.",
        args: &[ArgSpec {
            name: "value",
            kind: OPACITY,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.opacity-up",
        summary: "Make the window more opaque by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.opacity-down",
        summary: "Make the window more transparent by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.opacity-reset",
        summary: "Reset the window opacity to 85 %.",
        args: &[],
    },
    CommandSpec {
        name: "view.reading-colors",
        summary: "Choose the editor's reading colours.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(READING_COLORS),
            required: true,
        }],
    },
    CommandSpec {
        name: "view.reading-colors-next",
        summary: "Cycle the editor's reading colours.",
        args: &[],
    },
    CommandSpec {
        name: "view.title-bar",
        summary: "Choose Gimbal Text's own title bar or the desktop's.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::TITLE_BAR_MODES),
            required: true,
        }],
    },
    CommandSpec {
        name: "view.restore-session",
        summary: "Toggle restoring the last session at start.",
        args: &[],
    },
    CommandSpec {
        name: "view.trim-trailing-spaces",
        summary: "Toggle trimming trailing spaces on save.",
        args: &[],
    },
    CommandSpec {
        name: "view.final-newline",
        summary: "Choose whether saved files end in a newline: auto, on or off.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(&["auto", "on", "off"]),
            required: true,
        }],
    },
    CommandSpec {
        name: "view.set-word-wrap",
        summary: "Set word wrap to automatic, on or off.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(&["auto", "on", "off"]),
            required: true,
        }],
    },
    CommandSpec {
        name: "view.interface-font",
        summary: "Set the interface font.",
        args: &[ArgSpec {
            name: "font",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.interface-font-default",
        summary: "Use the desktop's interface font.",
        args: &[],
    },
    CommandSpec {
        name: "view.editor-font",
        summary: "Set the editor font.",
        args: &[ArgSpec {
            name: "font",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.editor-font-default",
        summary: "Use the desktop's monospace font.",
        args: &[],
    },
    CommandSpec {
        name: "view.line-numbers",
        summary: "Toggle line numbers.",
        args: &[],
    },
    CommandSpec {
        name: "view.current-line",
        summary: "Toggle the current-line highlight.",
        args: &[],
    },
    CommandSpec {
        name: "view.bracket-match",
        summary: "Toggle bracket matching.",
        args: &[],
    },
    CommandSpec {
        name: "view.auto-indent",
        summary: "Toggle auto-indent.",
        args: &[],
    },
    CommandSpec {
        name: "view.show-whitespace",
        summary: "Toggle visible whitespace.",
        args: &[],
    },
    CommandSpec {
        name: "view.word-wrap",
        summary: "Cycle word wrap: automatic, on, off.",
        args: &[],
    },
    CommandSpec {
        name: "view.goto-line",
        summary: "Jump to a line number.",
        args: &[],
    },
    CommandSpec {
        name: "view.outline",
        summary: "Show the Outline sidebar page.",
        args: &[],
    },
    CommandSpec {
        name: "outline.jump",
        summary: "Jump to a row in the Outline sidebar page.",
        args: &[ArgSpec {
            name: "row",
            kind: TEXT_INDEX,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.problems",
        summary: "Show the Problems sidebar page.",
        args: &[],
    },
    CommandSpec {
        name: "editor.complete",
        summary: "Ask the language server for completions at the cursor.",
        args: &[],
    },
    CommandSpec {
        name: "editor.signature-help",
        summary: "Ask the language server for the call's signature.",
        args: &[],
    },
    CommandSpec {
        name: "editor.word-completion",
        summary: "Offer words from the open documents in the completion list.",
        args: &[],
    },
    CommandSpec {
        name: "editor.completion-trigger",
        summary: "Choose when typing opens the completion list.",
        args: &[ArgSpec {
            name: "trigger",
            kind: ArgKind::Choice(crate::config::COMPLETION_TRIGGERS),
            required: true,
        }],
    },
    CommandSpec {
        name: "editor.add-cursor-above",
        summary: "Add a cursor on the line above, at the same display column.",
        args: &[],
    },
    CommandSpec {
        name: "editor.add-cursor-below",
        summary: "Add a cursor on the line below, at the same display column.",
        args: &[],
    },
    CommandSpec {
        name: "editor.collapse-cursors",
        summary: "Drop every extra cursor and keep the primary.",
        args: &[],
    },
    CommandSpec {
        name: "editor.add-next-match",
        summary: "Select the word at the cursor, then add a cursor at the next match.",
        args: &[],
    },
    CommandSpec {
        name: "editor.add-all-matches",
        summary: "Add a cursor at every match of the selection.",
        args: &[],
    },
    CommandSpec {
        name: "editor.remove-last-cursor",
        summary: "Remove the most recently added cursor.",
        args: &[],
    },
    CommandSpec {
        name: "editor.toggle-block-mode",
        summary: "Turn block (column) selection on or off: Shift+arrows then grow a block.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.goto-definition",
        summary: "Go to the definition of the name at the cursor.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.find-references",
        summary: "Show references to the name at the cursor.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.rename",
        summary: "Rename the name at the cursor across files.",
        args: &[],
    },
    CommandSpec {
        name: "navigate.back",
        summary: "Go back in the window’s navigation history.",
        args: &[],
    },
    CommandSpec {
        name: "navigate.forward",
        summary: "Go forward in the window’s navigation history.",
        args: &[],
    },
    CommandSpec {
        name: "editor.format",
        summary: "Format the selection or document.",
        args: &[],
    },
    CommandSpec {
        name: "editor.format-on-save",
        summary: "Toggle language-server formatting before saving.",
        args: &[],
    },
    CommandSpec {
        name: "search.clear-references",
        summary: "Return the Search page to project search.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.goto-definition-at",
        summary: "Go to the definition of the clicked name.",
        args: &[ArgSpec {
            name: "offset",
            kind: ArgKind::Number {
                min: 0,
                max: i32::MAX as i64,
            },
            required: true,
        }],
    },
    CommandSpec {
        name: "lsp.choose-definition",
        summary: "Open the selected definition.",
        args: &[ArgSpec {
            name: "index",
            kind: ArgKind::Number {
                min: 0,
                max: i32::MAX as i64,
            },
            required: true,
        }],
    },
    CommandSpec {
        name: "lsp.rename-to",
        summary: "Rename the prepared symbol.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "lsp.hover",
        summary: "Show the language server's hover information at the cursor.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.next-diagnostic",
        summary: "Move to the next diagnostic in the focused file.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.previous-diagnostic",
        summary: "Move to the previous diagnostic in the focused file.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.restart",
        summary: "Restart the focused document's server and reset its crash count.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.restart-language",
        summary: "Restart every server of one language from Settings.",
        args: &[ArgSpec {
            name: "language",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "lsp.stop",
        summary: "Stop the focused document's server.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.stop-language",
        summary: "Stop every server of one language.",
        args: &[ArgSpec {
            name: "language",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "lsp.show-log",
        summary: "Open the log at the language server's lines.",
        args: &[],
    },
    CommandSpec {
        name: "lsp.set-enabled",
        summary: "Turn one language's server on or off and write it to config.toml.",
        args: &[
            ArgSpec {
                name: "language",
                kind: ArgKind::Text,
                required: true,
            },
            ArgSpec {
                name: "enabled",
                kind: ArgKind::Bool,
                required: true,
            },
        ],
    },
    CommandSpec {
        name: "view.color-scheme",
        summary: "Choose the syntax colour scheme.",
        args: &[ArgSpec {
            name: "scheme",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.vim-mode",
        summary: "Toggle Vim mode.",
        args: &[],
    },
    CommandSpec {
        name: "search.quick-open",
        summary: "Find a project file by name and open it.",
        args: &[],
    },
    CommandSpec {
        name: "search.find-in-files",
        summary: "Search every file in the project.",
        args: &[],
    },
    CommandSpec {
        name: "search.next-result",
        summary: "Open the next find-in-files result.",
        args: &[],
    },
    CommandSpec {
        name: "search.previous-result",
        summary: "Open the previous find-in-files result.",
        args: &[],
    },
    CommandSpec {
        name: "search.replace-in-files",
        summary: "Open the Search page and show the replace field.",
        args: &[],
    },
    CommandSpec {
        name: "search.toggle-replace",
        summary: "Show or hide the Search page's replace field.",
        args: &[],
    },
    CommandSpec {
        name: "search.replace-all",
        summary: "Replace every find-in-files match in the project.",
        args: &[],
    },
    CommandSpec {
        name: "search.replace-match",
        summary: "Replace one find-in-files match.",
        args: &[
            ArgSpec {
                name: "path",
                kind: ArgKind::Text,
                required: true,
            },
            ArgSpec {
                name: "line",
                kind: TEXT_INDEX,
                required: true,
            },
            ArgSpec {
                name: "start",
                kind: TEXT_INDEX,
                required: true,
            },
            ArgSpec {
                name: "end",
                kind: TEXT_INDEX,
                required: true,
            },
        ],
    },
    CommandSpec {
        name: "search.replace-in-file",
        summary: "Replace every find-in-files match in one file.",
        args: &[ArgSpec {
            name: "path",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "edit.find",
        summary: "Find in the current file.",
        args: &[],
    },
    CommandSpec {
        name: "edit.replace",
        summary: "Find and replace in the current file.",
        args: &[],
    },
    CommandSpec {
        name: "edit.find-next",
        summary: "Go to the next match.",
        args: &[],
    },
    CommandSpec {
        name: "edit.find-previous",
        summary: "Go to the previous match.",
        args: &[],
    },
    CommandSpec {
        name: "edit.find-select-all",
        summary: "Put a cursor on every match of the find bar's search.",
        args: &[],
    },
    CommandSpec {
        name: "edit.replace-one",
        summary: "Replace the next match.",
        args: &[],
    },
    CommandSpec {
        name: "edit.replace-all",
        summary: "Replace every match.",
        args: &[],
    },
    CommandSpec {
        name: "edit.find-regex",
        summary: "Toggle regular expressions in the find bar.",
        args: &[],
    },
    CommandSpec {
        name: "edit.find-case",
        summary: "Toggle case-sensitive searching.",
        args: &[],
    },
    CommandSpec {
        name: "edit.find-word",
        summary: "Toggle whole-word searching.",
        args: &[],
    },
    CommandSpec {
        name: "spell.toggle",
        summary: "Toggle spell check for this file type.",
        args: &[],
    },
    CommandSpec {
        name: "spell.language",
        summary: "Choose the spell-check language for this file type.",
        args: &[ArgSpec {
            name: "language",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "spell.enabled",
        summary: "Turn spell checking on or off for every file type.",
        args: &[],
    },
    CommandSpec {
        name: "spell.default-language",
        summary: "Set the default spell-check language.",
        args: &[ArgSpec {
            name: "language",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "spell.default-language-reset",
        summary: "Use the dictionary provider's default spell-check language.",
        args: &[],
    },
];

pub fn spec(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|command| command.name == name)
}

/// Commands that show or change something in the focused document's text. A
/// viewport showing its Markdown rendered goes back to the source before one
/// of these runs, so nothing is ever edited or selected out of sight.
const TEXT_COMMANDS: &[&str] = &[
    "edit.find",
    "edit.replace",
    "edit.find-next",
    "edit.find-previous",
    "edit.find-select-all",
    "edit.replace-one",
    "edit.replace-all",
    "view.goto-line",
    "editor.complete",
    "editor.signature-help",
    "editor.format",
    "editor.add-cursor-above",
    "editor.add-cursor-below",
    "editor.add-next-match",
    "editor.add-all-matches",
    "editor.remove-last-cursor",
    "editor.toggle-block-mode",
    "lsp.goto-definition",
    "lsp.find-references",
    "lsp.rename",
    "lsp.hover",
    "lsp.next-diagnostic",
    "lsp.previous-diagnostic",
];

pub fn acts_on_text(name: &str) -> bool {
    TEXT_COMMANDS.contains(&name)
}

/// Every command a shortcut may run: no required argument, and not one of
/// the keybinding editor's own writes (Gimbal Files' `bindable_commands`
/// rule, P2as). A shortcut supplies no arguments, so a command that needs one
/// could never run.
pub fn bindable_commands() -> Vec<&'static str> {
    COMMANDS
        .iter()
        .filter(|command| {
            command.args.iter().all(|argument| !argument.required)
                && !command.name.starts_with("shortcut.")
        })
        .map(|command| command.name)
        .collect()
}

pub fn is_bindable(name: &str) -> bool {
    bindable_commands().contains(&name)
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    Number(i64),
    Decimal(f64),
    Text(String),
    Bool(bool),
}

impl fmt::Display for ArgValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgValue::Number(value) => write!(f, "{value}"),
            ArgValue::Decimal(value) => write!(f, "{value:.2}"),
            ArgValue::Text(value) => f.write_str(value),
            ArgValue::Bool(value) => write!(f, "{value}"),
        }
    }
}

/// One call: a command name and its arguments, in the order given.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Invocation {
    name: String,
    args: Vec<(String, ArgValue)>,
}

impl Invocation {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, name: &str, value: impl Into<ArgValue>) -> Self {
        self.args.push((name.to_string(), value.into()));
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn args(&self) -> &[(String, ArgValue)] {
        &self.args
    }

    /// One argument's value, if present.
    pub fn get(&self, name: &str) -> Option<&ArgValue> {
        self.args
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
}

impl From<i64> for ArgValue {
    fn from(value: i64) -> Self {
        ArgValue::Number(value)
    }
}

impl From<f64> for ArgValue {
    fn from(value: f64) -> Self {
        ArgValue::Decimal(value)
    }
}

impl From<bool> for ArgValue {
    fn from(value: bool) -> Self {
        ArgValue::Bool(value)
    }
}

impl From<&str> for ArgValue {
    fn from(value: &str) -> Self {
        ArgValue::Text(value.to_string())
    }
}

impl From<String> for ArgValue {
    fn from(value: String) -> Self {
        ArgValue::Text(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandErrorKind {
    UnknownCommand,
    UnknownArgument,
    DuplicateArgument,
    MissingArgument,
    WrongType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError {
    pub kind: CommandErrorKind,
    pub command: String,
    pub detail: String,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} ({})",
            self.command,
            self.detail,
            error_label(self.kind)
        )
    }
}

fn error_label(kind: CommandErrorKind) -> &'static str {
    match kind {
        CommandErrorKind::UnknownCommand => "unknown command",
        CommandErrorKind::UnknownArgument => "unknown argument",
        CommandErrorKind::DuplicateArgument => "duplicate argument",
        CommandErrorKind::MissingArgument => "missing argument",
        CommandErrorKind::WrongType => "wrong type",
    }
}

/// Check an invocation against the catalogue.
pub fn validate(invocation: &Invocation) -> Result<&'static CommandSpec, CommandError> {
    let Some(command) = spec(invocation.name()) else {
        return Err(CommandError {
            kind: CommandErrorKind::UnknownCommand,
            command: invocation.name().to_string(),
            detail: format!("no command is named {:?}", invocation.name()),
        });
    };
    for (index, (name, _)) in invocation.args().iter().enumerate() {
        if invocation.args()[..index]
            .iter()
            .any(|(earlier, _)| earlier == name)
        {
            return Err(CommandError {
                kind: CommandErrorKind::DuplicateArgument,
                command: command.name.to_string(),
                detail: format!("{name:?} is given twice"),
            });
        }
    }
    for (name, _) in invocation.args() {
        if !command.args.iter().any(|arg| arg.name == name) {
            return Err(CommandError {
                kind: CommandErrorKind::UnknownArgument,
                command: command.name.to_string(),
                detail: format!("{name:?} is not an argument of {}", command.name),
            });
        }
    }
    for arg in command.args {
        let value = invocation.get(arg.name);
        let Some(value) = value else {
            if arg.required {
                return Err(CommandError {
                    kind: CommandErrorKind::MissingArgument,
                    command: command.name.to_string(),
                    detail: format!("{:?} is required", arg.name),
                });
            }
            continue;
        };
        if !matches(arg.kind, value) {
            return Err(CommandError {
                kind: CommandErrorKind::WrongType,
                command: command.name.to_string(),
                detail: format!("{:?} is not {}", arg.name, kind_label(arg.kind)),
            });
        }
    }
    Ok(command)
}

fn matches(kind: ArgKind, value: &ArgValue) -> bool {
    match (kind, value) {
        (ArgKind::Number { min, max }, ArgValue::Number(number)) => (min..=max).contains(number),
        (ArgKind::Decimal { min, max }, ArgValue::Decimal(number)) => {
            number.is_finite() && (min..=max).contains(number)
        }
        (ArgKind::Text, ArgValue::Text(text)) => !text.trim().is_empty(),
        (ArgKind::Bool, ArgValue::Bool(_)) => true,
        (ArgKind::Choice(options), ArgValue::Text(text)) => options.contains(&text.as_str()),
        _ => false,
    }
}

fn kind_label(kind: ArgKind) -> String {
    match kind {
        ArgKind::Number { min, max } => format!("a number in {min}–{max}"),
        ArgKind::Decimal { min, max } => format!("a number in {min:.2}–{max:.2}"),
        ArgKind::Text => "a non-empty string".to_string(),
        ArgKind::Bool => "true or false".to_string(),
        ArgKind::Choice(options) => format!("one of {}", options.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_commands_exist_and_reading_commands_are_not_among_them() {
        for name in TEXT_COMMANDS {
            assert!(spec(name).is_some(), "{name} is not a command");
        }
        // These leave a rendered Markdown viewport as it is.
        for name in [
            "markdown.render",
            "markdown.preview",
            "file.save",
            "tab.next",
            "split.focus-next",
            "view.text-zoom-in",
            "view.outline",
            "outline.jump",
        ] {
            assert!(spec(name).is_some(), "{name} is not a command");
            assert!(!acts_on_text(name), "{name}");
        }
    }

    #[test]
    fn every_command_has_a_unique_name_and_a_summary() {
        for (index, command) in COMMANDS.iter().enumerate() {
            assert!(!command.summary.is_empty(), "{}", command.name);
            assert!(command.name.contains('.'), "{}", command.name);
            assert!(
                !COMMANDS[..index]
                    .iter()
                    .any(|earlier| earlier.name == command.name),
                "{} is listed twice",
                command.name
            );
            for arg in command.args {
                assert!(!arg.name.is_empty());
            }
        }
    }

    #[test]
    fn every_default_shortcut_names_a_command() {
        for (name, accelerators) in crate::config::DEFAULT_SHORTCUTS {
            assert!(spec(name).is_some(), "{name} has no command");
            assert!(!accelerators.is_empty(), "{name} has no accelerator");
            for accelerator in *accelerators {
                assert!(!accelerator.is_empty(), "{name} has an empty shortcut");
            }
        }
    }

    #[test]
    fn a_bindable_command_takes_no_required_argument() {
        let bindable = bindable_commands();
        assert!(bindable.contains(&"app.settings"));
        assert!(!bindable.contains(&"project.open"));
        assert!(!bindable.contains(&"shortcut.set"));
        for name in bindable {
            let command = spec(name).expect("a catalogue entry");
            assert!(
                command.args.iter().all(|argument| !argument.required),
                "{name} takes a required argument"
            );
            assert!(!name.starts_with("shortcut."), "{name} writes shortcuts");
        }
    }

    #[test]
    fn every_bindable_command_has_an_action_to_run() {
        // `install_actions` installs one GAction per no-argument command, so a
        // bindable command with an optional-only argument would have a
        // shortcut that never fires.
        for name in bindable_commands() {
            let command = spec(name).expect("a catalogue entry");
            assert!(
                command.args.is_empty(),
                "{name} is bindable but has no installed action"
            );
        }
    }

    #[test]
    fn the_text_zoom_commands_exist() {
        for name in [
            "view.text-zoom-in",
            "view.text-zoom-out",
            "view.text-zoom-reset",
        ] {
            assert!(spec(name).is_some(), "{name}");
        }
    }

    #[test]
    fn a_plain_invocation_validates() {
        let command = validate(&Invocation::new("app.quit")).expect("app.quit");
        assert_eq!(command.name, "app.quit");
    }

    #[test]
    fn an_unknown_command_is_refused() {
        let error = validate(&Invocation::new("app.explode")).expect_err("unknown");
        assert_eq!(error.kind, CommandErrorKind::UnknownCommand);
    }

    #[test]
    fn unknown_and_duplicate_arguments_are_refused() {
        let error = validate(&Invocation::new("window.new").arg("path", "/tmp/x"))
            .expect_err("unknown argument");
        assert_eq!(error.kind, CommandErrorKind::UnknownArgument);
        assert!(error.detail.contains("path"), "{error}");

        let error = validate(&Invocation::new("app.quit").arg("x", 1i64).arg("x", 2i64))
            .expect_err("duplicate");
        assert_eq!(error.kind, CommandErrorKind::DuplicateArgument);
    }

    #[test]
    fn tab_move_needs_two_indices_in_range() {
        let command = validate(
            &Invocation::new("tab.move")
                .arg("from", 1i64)
                .arg("to", 3i64),
        )
        .expect("tab.move");
        assert_eq!(command.name, "tab.move");

        let error =
            validate(&Invocation::new("tab.move").arg("from", 1i64)).expect_err("missing to");
        assert_eq!(error.kind, CommandErrorKind::MissingArgument);

        let error = validate(
            &Invocation::new("tab.move")
                .arg("from", 1i64)
                .arg("to", -1i64),
        )
        .expect_err("negative to");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
    }

    #[test]
    fn opacity_takes_a_decimal_in_the_configs_range() {
        let command = validate(&Invocation::new("view.set-opacity").arg("value", 0.65f64))
            .expect("a decimal opacity");
        assert_eq!(command.name, "view.set-opacity");
        for value in [0.50f64, 1.00] {
            validate(&Invocation::new("view.set-opacity").arg("value", value))
                .unwrap_or_else(|error| panic!("{value}: {error}"));
        }
        for value in [0.49f64, 1.01, -1.0] {
            let error = validate(&Invocation::new("view.set-opacity").arg("value", value))
                .expect_err("out of range");
            assert_eq!(error.kind, CommandErrorKind::WrongType, "{value}");
        }
        let error = validate(&Invocation::new("view.set-opacity").arg("value", 85i64))
            .expect_err("an integer is not a decimal value");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
    }

    #[test]
    fn reading_colors_takes_only_the_three_values() {
        for value in crate::config::READING_COLORS {
            validate(&Invocation::new("view.reading-colors").arg("value", *value))
                .unwrap_or_else(|error| panic!("{value}: {error}"));
        }
        let error = validate(&Invocation::new("view.reading-colors").arg("value", "sepia"))
            .expect_err("not a reading colour");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
        for name in [
            "view.opacity-up",
            "view.opacity-down",
            "view.opacity-reset",
            "view.reading-colors-next",
        ] {
            assert!(spec(name).is_some(), "{name}");
        }
    }

    #[test]
    fn a_colour_scheme_name_is_required() {
        let error = validate(&Invocation::new("view.color-scheme")).expect_err("missing scheme");
        assert_eq!(error.kind, CommandErrorKind::MissingArgument);
        let error = validate(&Invocation::new("view.color-scheme").arg("scheme", " "))
            .expect_err("blank scheme");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
        let command = validate(&Invocation::new("view.color-scheme").arg("scheme", "Adwaita"))
            .expect("a scheme");
        assert_eq!(command.name, "view.color-scheme");
    }

    #[test]
    fn the_file_search_and_spelling_commands_validate() {
        for name in [
            "file.open",
            "file.save",
            "file.save-as",
            "file.save-all",
            "file.save-as-admin",
            "file.open-as-admin",
            "file.reload",
            "file.keep-mine",
            "file.dismiss-notice",
            "tab.close-discard",
            "tab.save-and-close",
            "edit.find",
            "edit.replace",
            "edit.find-next",
            "edit.find-previous",
            "edit.replace-one",
            "edit.replace-all",
            "edit.find-regex",
            "edit.find-case",
            "edit.find-word",
            "spell.toggle",
        ] {
            validate(&Invocation::new(name)).unwrap_or_else(|error| panic!("{error}"));
        }
        for ending in ["lf", "crlf", "cr"] {
            validate(&Invocation::new("file.line-ending").arg("ending", ending))
                .unwrap_or_else(|error| panic!("{error}"));
        }
        assert_eq!(
            validate(&Invocation::new("file.line-ending").arg("ending", "native"))
                .expect_err("native is not a choice")
                .kind,
            CommandErrorKind::WrongType
        );
        validate(&Invocation::new("file.reopen-encoding").arg("encoding", "UTF-8"))
            .expect("an encoding");
        validate(&Invocation::new("spell.language").arg("language", "en_US"))
            .expect("a spelling language");
        validate(&Invocation::new("file.open-path").arg("path", "/tmp/notes.md")).expect("a path");
    }

    #[test]
    fn the_project_tree_commands_validate() {
        for name in [
            "project.open-dialog",
            "project.close",
            "project.reveal-active-file",
            "view.sidebar",
            "view.focus-sidebar",
            "view.show-ignored",
        ] {
            validate(&Invocation::new(name)).unwrap_or_else(|error| panic!("{error}"));
        }
        validate(&Invocation::new("project.open").arg("path", "/tmp/work")).expect("project.open");
        for name in [
            "tree.open",
            "tree.open-new-window",
            "tree.copy-path",
            "tree.show-in-files",
            "tree.new-file",
            "tree.new-folder",
            "tree.rename",
            "tree.trash",
        ] {
            validate(&Invocation::new(name).arg("path", "/tmp/work/a.txt"))
                .unwrap_or_else(|error| panic!("{error}"));
        }
    }

    #[test]
    fn the_project_search_commands_validate() {
        for name in [
            "search.quick-open",
            "search.find-in-files",
            "search.next-result",
            "search.previous-result",
            "search.replace-in-files",
            "search.toggle-replace",
            "search.replace-all",
        ] {
            validate(&Invocation::new(name)).unwrap_or_else(|error| panic!("{error}"));
        }
        validate(
            &Invocation::new("search.replace-match")
                .arg("path", "/tmp/work/a.txt")
                .arg("line", 12i64)
                .arg("start", 4i64)
                .arg("end", 10i64),
        )
        .expect("search.replace-match");
        validate(&Invocation::new("search.replace-in-file").arg("path", "/tmp/work/a.txt"))
            .expect("search.replace-in-file");
    }

    #[test]
    fn argument_rules() {
        let number = ArgKind::Number { min: 0, max: 10 };
        assert!(!matches(number, &ArgValue::Number(11)));
        assert!(matches(number, &ArgValue::Number(10)));
        assert!(!matches(ArgKind::Text, &ArgValue::Text("  ".into())));
        assert!(matches(ArgKind::Text, &ArgValue::Text("x".into())));
        assert!(!matches(
            ArgKind::Choice(&["a", "b"]),
            &ArgValue::Text("c".into())
        ));
        assert!(!matches(ArgKind::Bool, &ArgValue::Number(1)));
    }

    #[test]
    fn the_error_display_names_the_command() {
        let error = validate(&Invocation::new("nope")).expect_err("unknown");
        assert!(error.to_string().starts_with("nope: "), "{error}");
        assert!(error.to_string().contains("unknown command"), "{error}");
    }
}
