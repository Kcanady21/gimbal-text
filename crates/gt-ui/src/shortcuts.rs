// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/hotkeys.rs
//! M2e: the Keyboard Shortcuts editor (Gimbal Files' P2as).
//!
//! The editor lists every command a shortcut can run, shows its current keys
//! as GNOME-ordered keycaps, and adds, removes, replaces and resets them. A
//! change is one of gt-core's `shortcut.*` commands; `State` writes
//! `[shortcuts]` and reinstalls the application accelerators.
//!
//! While a row captures, `State::suspend_shortcuts` clears the application
//! accelerators: GTK would otherwise run a bound key (F9) before this page's
//! Capture-phase controller could take it. The capture ends by restoring them.
//!
//! The capture rule is a pure function over a GDK keyval and modifier state,
//! so it is tested without a display. GTK only supplies the event.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::app::State;
use crate::look::tokens::{GAP_S, scaled};
use crate::window::EditorWindow;
use gt_core::command::{self, Caller, Invocation};
use gt_core::config::{Config, default_shortcuts};

const HINT: &str = "A shortcut your desktop already uses (Mango, niri…) never reaches \
                    Gimbal Text. Pick another one.";

const PRINTABLE_REFUSAL: &str = "Add Ctrl, Alt or Super to a letter or number.";
const TAB_REFUSAL: &str = "Tab and Return need Ctrl, Alt or Super.";
const BARE_REFUSAL: &str = "Use a function, arrow, editing or media key for a bare shortcut.";

/// What one key press means while a row is capturing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    /// A lone modifier: keep waiting for a real key.
    Ignore,
    /// Escape or Backspace ends capture without a change.
    Cancel,
    /// A printable key with no Ctrl, Alt or Super would break typing.
    Refused(&'static str),
    /// A usable accelerator, already normalized with the lowercase keyval and
    /// the masked modifier state.
    Allowed {
        key: gdk::Key,
        modifiers: gdk::ModifierType,
    },
}

/// The capture rule. `default_mask` is `gtk::accelerator_get_default_mod_mask`
/// from the UI; the tests pass the same four modifiers directly, so the rule
/// stays pure. Shift is always kept, even if the caller's mask omits it.
pub fn capture(
    key: gdk::Key,
    modifiers: gdk::ModifierType,
    default_mask: gdk::ModifierType,
) -> Capture {
    if key == gdk::Key::Escape || key == gdk::Key::BackSpace {
        return Capture::Cancel;
    }
    if is_lone_modifier(key) {
        return Capture::Ignore;
    }

    let effective = (modifiers & default_mask) | (modifiers & gdk::ModifierType::SHIFT_MASK);
    let command_modifier = effective.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );

    if !command_modifier {
        if matches!(key, gdk::Key::Tab | gdk::Key::Return | gdk::Key::KP_Enter) {
            return Capture::Refused(TAB_REFUSAL);
        }
        if key.to_unicode().is_some_and(|c| !c.is_control()) {
            return Capture::Refused(PRINTABLE_REFUSAL);
        }
        if !bare_allowed(key) {
            return Capture::Refused(BARE_REFUSAL);
        }
    }

    Capture::Allowed {
        key: key.to_lower(),
        modifiers: effective,
    }
}

fn is_lone_modifier(key: gdk::Key) -> bool {
    matches!(
        key,
        gdk::Key::Shift_L
            | gdk::Key::Shift_R
            | gdk::Key::Control_L
            | gdk::Key::Control_R
            | gdk::Key::Alt_L
            | gdk::Key::Alt_R
            | gdk::Key::Super_L
            | gdk::Key::Super_R
            | gdk::Key::Hyper_L
            | gdk::Key::Hyper_R
            | gdk::Key::Meta_L
            | gdk::Key::Meta_R
            | gdk::Key::ISO_Level3_Shift
            | gdk::Key::ISO_Level5_Shift
            | gdk::Key::Caps_Lock
            | gdk::Key::Shift_Lock
            | gdk::Key::Num_Lock
    )
}

/// The keys a shortcut may use with no Ctrl, Alt or Super: the function keys,
/// the editing and arrow keys, and the media keys.
fn bare_allowed(key: gdk::Key) -> bool {
    if (gdk::Key::F1..=gdk::Key::F35).contains(&key) {
        return true;
    }
    matches!(
        key,
        gdk::Key::Delete
            | gdk::Key::Insert
            | gdk::Key::Home
            | gdk::Key::End
            | gdk::Key::Page_Up
            | gdk::Key::Page_Down
            | gdk::Key::Left
            | gdk::Key::Right
            | gdk::Key::Up
            | gdk::Key::Down
            | gdk::Key::AudioPlay
            | gdk::Key::AudioPause
            | gdk::Key::AudioStop
            | gdk::Key::AudioPrev
            | gdk::Key::AudioNext
            | gdk::Key::AudioRewind
            | gdk::Key::AudioForward
            | gdk::Key::AudioRepeat
            | gdk::Key::AudioRandomPlay
            | gdk::Key::AudioMedia
            | gdk::Key::AudioMute
            | gdk::Key::AudioRaiseVolume
            | gdk::Key::AudioLowerVolume
            | gdk::Key::AudioMicMute
            | gdk::Key::MonBrightnessUp
            | gdk::Key::MonBrightnessDown
            | gdk::Key::Eject
            | gdk::Key::Sleep
            | gdk::Key::Suspend
            | gdk::Key::WakeUp
            | gdk::Key::ScreenSaver
            | gdk::Key::Battery
            | gdk::Key::Bluetooth
            | gdk::Key::WLAN
            | gdk::Key::WWAN
            | gdk::Key::RFKill
    )
}

/// The readable name of every bindable command. One table, so a row can never
/// show a raw command name. The test below keeps it exactly in step with
/// [`gt_core::command::bindable_commands`].
pub const NAMES: &[(&str, &str)] = &[
    ("app.quit", "Quit Gimbal Text"),
    ("app.settings", "Open Settings"),
    ("window.new", "New window"),
    ("session.manage", "Open the session picker"),
    ("file.open", "Open a file"),
    ("file.save", "Save"),
    ("file.save-as", "Save As"),
    ("file.save-all", "Save All"),
    ("file.save-as-admin", "Save as administrator"),
    ("file.open-as-admin", "Open as administrator"),
    ("file.reload", "Reload from disk"),
    ("file.keep-mine", "Keep my version"),
    ("file.dismiss-notice", "Dismiss the file notice"),
    ("tab.new", "New tab"),
    ("tab.close", "Close tab"),
    ("markdown.preview", "Show or hide the Markdown preview"),
    (
        "markdown.render",
        "Show Markdown rendered in place, or its source",
    ),
    ("tab.close-discard", "Close tab and discard"),
    ("tab.save-and-close", "Save and close tab"),
    ("tab.next", "Next tab"),
    ("tab.previous", "Previous tab"),
    ("tab.open-in-own-tab", "Open in its own tab"),
    ("group.split", "Split the view"),
    ("group.close", "Close the split group"),
    ("split.add-column", "Add a column"),
    ("split.show-in-new-tile", "Show in a new tile"),
    ("split.move-tile-left", "Move the tile left"),
    ("split.move-tile-right", "Move the tile right"),
    ("split.move-tile-up", "Move the tile up"),
    ("split.move-tile-down", "Move the tile down"),
    ("split.focus-left", "Focus the tile on the left"),
    ("split.focus-right", "Focus the tile on the right"),
    ("split.focus-up", "Focus the tile above"),
    ("split.focus-down", "Focus the tile below"),
    ("split.focus-previous", "Focus the previous tile"),
    ("split.focus-next", "Focus the next tile"),
    ("view.sidebar", "Toggle the sidebar"),
    ("view.focus-sidebar", "Focus the sidebar"),
    ("view.show-ignored", "Show or hide ignored files"),
    ("view.scale-up", "Larger interface"),
    ("view.scale-down", "Smaller interface"),
    ("view.scale-reset", "Reset the interface size"),
    ("view.ui-text-larger", "Larger interface text"),
    ("view.ui-text-smaller", "Smaller interface text"),
    ("view.ui-text-reset", "Reset the interface text"),
    ("view.text-zoom-in", "Larger editor text"),
    ("view.text-zoom-out", "Smaller editor text"),
    ("view.text-zoom-reset", "Reset the editor text"),
    ("view.split-gap-larger", "Wider pane gap"),
    ("view.split-gap-smaller", "Narrower pane gap"),
    ("view.split-gap-reset", "Reset the pane gap"),
    ("view.opacity-up", "More opaque window"),
    ("view.opacity-down", "More transparent window"),
    ("view.opacity-reset", "Reset the window opacity"),
    ("view.reading-colors-next", "Cycle the reading colours"),
    ("view.restore-session", "Restore the last session at start"),
    ("view.trim-trailing-spaces", "Trim trailing spaces on save"),
    (
        "view.interface-font-default",
        "Use the desktop's interface font",
    ),
    ("view.editor-font-default", "Use the desktop's editor font"),
    ("view.line-numbers", "Show line numbers"),
    ("view.current-line", "Highlight the current line"),
    ("view.bracket-match", "Highlight matching brackets"),
    ("view.auto-indent", "Auto-indent"),
    ("view.show-whitespace", "Show whitespace"),
    ("view.word-wrap", "Cycle word wrap"),
    ("view.goto-line", "Go to a line"),
    ("view.outline", "Show Outline"),
    ("view.problems", "Show Problems"),
    ("editor.complete", "Complete at the cursor"),
    ("editor.add-cursor-above", "Add a cursor above"),
    ("editor.add-cursor-below", "Add a cursor below"),
    ("editor.collapse-cursors", "Collapse to one cursor"),
    ("editor.add-next-match", "Add a cursor at the next match"),
    ("editor.add-all-matches", "Add a cursor at every match"),
    ("editor.remove-last-cursor", "Remove the last added cursor"),
    ("editor.toggle-block-mode", "Block selection mode"),
    ("editor.signature-help", "Show the call's signature"),
    ("editor.word-completion", "Offer words from open documents"),
    ("lsp.goto-definition", "Go to Definition"),
    ("lsp.find-references", "Find References"),
    ("lsp.rename", "Rename Symbol"),
    ("navigate.back", "Navigate Back"),
    ("navigate.forward", "Navigate Forward"),
    ("editor.format", "Format"),
    ("editor.format-on-save", "Toggle Format on Save"),
    ("lsp.hover", "Show hover information"),
    ("lsp.next-diagnostic", "Next diagnostic"),
    ("lsp.previous-diagnostic", "Previous diagnostic"),
    ("lsp.restart", "Restart the language server"),
    ("lsp.stop", "Stop the language server"),
    ("lsp.show-log", "Show the language-server log"),
    ("view.vim-mode", "Vim mode"),
    ("search.quick-open", "Quick open"),
    ("search.find-in-files", "Find in files"),
    ("search.clear-references", "Back to search"),
    ("search.next-result", "Next result"),
    ("search.previous-result", "Previous result"),
    ("search.replace-in-files", "Replace in files"),
    (
        "search.toggle-replace",
        "Show or hide the replacement field",
    ),
    ("search.replace-all", "Replace every match"),
    ("edit.find", "Find"),
    ("edit.replace", "Replace"),
    ("edit.find-next", "Find next"),
    ("edit.find-previous", "Find previous"),
    ("edit.find-select-all", "Select all find matches"),
    ("edit.replace-one", "Replace this match"),
    ("edit.replace-all", "Replace all"),
    ("edit.find-regex", "Use a regular expression"),
    ("edit.find-case", "Match case"),
    ("edit.find-word", "Match whole words"),
    ("spell.toggle", "Spell check this file type"),
    ("spell.enabled", "Spell check every file type"),
    (
        "spell.default-language-reset",
        "Use the default spelling language",
    ),
    ("project.open-dialog", "Open a folder"),
    ("project.close", "Close the folder"),
    ("project.reveal-active-file", "Reveal the active file"),
];

pub fn name_for(command: &str) -> Option<&'static str> {
    NAMES
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, label)| *label)
}

/// A readable name for a command that may be outside the editor's list, used
/// by the conflict sentence. A hand-written binding can name a command with
/// required arguments; its catalogue summary reads better than the raw name.
fn display_command(command: &str) -> String {
    if let Some(name) = name_for(command) {
        return name.to_string();
    }
    command::spec(command)
        .map(|spec| spec.summary.trim_end_matches('.').to_string())
        .unwrap_or_else(|| command.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    App,
    Files,
    Tabs,
    Splits,
    Project,
    Sessions,
    View,
    Spelling,
    Search,
    Editing,
}

impl Group {
    pub const ALL: [Group; 10] = [
        Group::Files,
        Group::Tabs,
        Group::Splits,
        Group::Project,
        Group::Sessions,
        Group::View,
        Group::Spelling,
        Group::Search,
        Group::Editing,
        Group::App,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::App => "App",
            Self::Files => "Files",
            Self::Tabs => "Tabs",
            Self::Splits => "Splits",
            Self::Project => "Project",
            Self::Sessions => "Sessions",
            Self::View => "View",
            Self::Spelling => "Spelling",
            Self::Search => "Search",
            Self::Editing => "Editing",
        }
    }
}

/// The area a command belongs to, from its catalogue prefix.
pub fn group_for(command: &str) -> Group {
    let area = command.split_once('.').map(|(area, _)| area).unwrap_or("");
    match area {
        "file" => Group::Files,
        "tab" => Group::Tabs,
        "group" | "split" => Group::Splits,
        "project" | "tree" => Group::Project,
        "session" => Group::Sessions,
        "view" => Group::View,
        "spell" => Group::Spelling,
        "search" => Group::Search,
        "edit" => Group::Editing,
        _ => Group::App,
    }
}

/// Whether a search query matches a row by its name or by one of its keys.
pub fn matches(query: &str, name: &str, accelerators: &[&str]) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    name.to_lowercase().contains(&query)
        || accelerators
            .iter()
            .any(|accelerator| key_text(accelerator).contains(&query))
}

/// Accelerators as a person says them: `<Control>t` also matches "ctrl".
fn key_text(accelerator: &str) -> String {
    accelerator
        .to_lowercase()
        .replace("<control>", "ctrl ")
        .replace("<primary>", "ctrl ")
        .replace("<alt>", "alt ")
        .replace("<shift>", "shift ")
        .replace("<super>", "super ")
        .replace("<hyper>", "hyper ")
        .replace("<meta>", "meta ")
}

/// The keys currently bound to a command, in the config's order.
pub fn shortcuts_for(config: &Config, command: &str) -> Vec<String> {
    config.accelerators(command)
}

/// Whether the row differs from the defaults, so Reset is worth showing.
pub fn differs_from_defaults(config: &Config, command: &str) -> bool {
    let now = shortcuts_for(config, command);
    let expected: Vec<String> = default_shortcuts(command)
        .iter()
        .map(|accelerator| accelerator.to_string())
        .collect();
    now != expected
}

/// Two accelerator spellings that name the same keys. `<Ctrl><Shift>b` and
/// `<Shift><Control>b` are one shortcut, so a conflict cannot slip through a
/// different spelling. Pure: it parses GTK's `<Modifier>key` form itself,
/// because `gtk::accelerator_parse` needs GTK to be initialised.
pub(crate) fn normalize_accelerator(accelerator: &str) -> Option<(String, String)> {
    let mut rest = accelerator.trim();
    let mut modifiers: Vec<&str> = Vec::new();
    while let Some(stripped) = rest.strip_prefix('<') {
        let end = stripped.find('>')?;
        let modifier = match stripped[..end].to_ascii_lowercase().as_str() {
            "control" | "primary" => "control",
            "alt" => "alt",
            "shift" => "shift",
            "super" => "super",
            "hyper" => "hyper",
            "meta" => "meta",
            _ => return None,
        };
        if !modifiers.contains(&modifier) {
            modifiers.push(modifier);
        }
        rest = &stripped[end + 1..];
    }
    if rest.is_empty() {
        return None;
    }
    modifiers.sort_unstable();
    Some((modifiers.join("+"), rest.to_ascii_lowercase()))
}

pub(crate) fn same_accelerator(left: &str, right: &str) -> bool {
    left == right
        || normalize_accelerator(left)
            .is_some_and(|left| Some(left) == normalize_accelerator(right))
}

/// An accelerator respelled in GNOME's order: Ctrl, Alt, Shift, Super, then
/// the key. Captured keys come from GDK in its own order (`<Shift><Control>r`
/// on Broadway and X11), but GNOME writes and shows Ctrl first, so the config
/// and `ShortcutLabel` both get this spelling. Unparseable text is returned
/// unchanged; existing entries in another order still parse and compare
/// through [`normalize_accelerator`].
pub(crate) fn ordered_accelerator(accelerator: &str) -> String {
    let mut rest = accelerator.trim();
    let mut modifiers: Vec<(u8, &'static str)> = Vec::new();
    while let Some(stripped) = rest.strip_prefix('<') {
        let Some(end) = stripped.find('>') else {
            return accelerator.to_string();
        };
        let (rank, name) = match stripped[..end].to_ascii_lowercase().as_str() {
            "control" | "primary" => (0, "Control"),
            "alt" => (1, "Alt"),
            "shift" => (2, "Shift"),
            "super" => (3, "Super"),
            "hyper" => (4, "Hyper"),
            "meta" => (5, "Meta"),
            _ => return accelerator.to_string(),
        };
        if !modifiers.iter().any(|(_, existing)| *existing == name) {
            modifiers.push((rank, name));
        }
        rest = &stripped[end + 1..];
    }
    if rest.is_empty() {
        return accelerator.to_string();
    }
    modifiers.sort_by_key(|(rank, _)| *rank);
    let mut ordered = String::new();
    for (_, name) in modifiers {
        ordered.push('<');
        ordered.push_str(name);
        ordered.push('>');
    }
    ordered.push_str(rest);
    ordered
}

/// The text of each keycap in a shortcut chip, already in GNOME's modifier
/// order. libadwaita's `ShortcutLabel` parses the accelerator and then prints
/// its modifiers in a fixed order with Shift first
/// (`libadwaita-1.9.1:src/adw-shortcut-label.c:get_labels`), whatever order
/// the string uses, so the chips are drawn from these parts instead (M2e r2).
/// Text GTK cannot parse is returned as the accelerator's one label.
pub(crate) fn chip_parts(accelerator: &str) -> Vec<String> {
    let ordered = ordered_accelerator(accelerator);
    let mut rest = ordered.as_str();
    let mut parts = Vec::new();
    while let Some(stripped) = rest.strip_prefix('<') {
        let Some(end) = stripped.find('>') else {
            return vec![ordered];
        };
        let label = match stripped[..end].to_ascii_lowercase().as_str() {
            "control" | "primary" => "Ctrl",
            "alt" => "Alt",
            "shift" => "Shift",
            "super" => "Super",
            "hyper" => "Hyper",
            "meta" => "Meta",
            _ => return vec![ordered],
        };
        parts.push(label.to_string());
        rest = &stripped[end + 1..];
    }
    if rest.is_empty() {
        return vec![ordered];
    }
    let key = gtk::accelerator_parse(rest)
        .map(|(key, modifiers)| gtk::accelerator_get_label(key, modifiers).to_string())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| rest.to_string());
    parts.push(key);
    parts
}

/// The other command that already owns `accelerator`, if any.
pub fn conflict(config: &Config, command: &str, accelerator: &str) -> Option<String> {
    command::bindable_commands()
        .into_iter()
        .filter(|other| *other != command)
        .find(|other| {
            config
                .accelerators(other)
                .iter()
                .any(|existing| same_accelerator(existing, accelerator))
        })
        .map(str::to_string)
}

// -------------------------------------------------------------------------
// The page
// -------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Notice {
    Refused {
        command: String,
        text: String,
    },
    Conflict {
        command: String,
        accelerator: String,
        other: String,
    },
}

/// Where focus belongs after the rebuild that a capture starts or ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusPlace {
    /// The row is waiting for a key: focus its Cancel button, inside the
    /// dialog, so the dialog's capture controller sees every key.
    Prompt,
    /// A capture just ended: hand focus back to the row's Add button.
    Row,
}

pub(crate) struct Editor {
    ui: Weak<EditorWindow>,
    state: Rc<State>,
    scale: f64,
    list: gtk::Box,
    scroller: gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    global: gtk::Label,
    capturing: RefCell<Option<String>>,
    notice: RefCell<Option<Notice>>,
    focus: RefCell<Option<(String, FocusPlace)>>,
}

/// Build the page body and its key controller. The rows and the search field
/// hold the editor weakly; Reset All and the dialog's `closed` hold it. The Settings dialog owns the
/// controller: it is a Capture-phase controller on the dialog so a captured
/// key never reaches the application accelerators.
pub(crate) fn page(
    ui: &Rc<EditorWindow>,
) -> (gtk::ScrolledWindow, Rc<Editor>, gtk::EventControllerKey) {
    let scale = ui.state().scale();
    let body = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));

    let hint = gtk::Label::builder()
        .label(HINT)
        .wrap(true)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .build();
    hint.add_css_class("dim-label");
    body.append(&hint);

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search by name or key"));
    body.append(&search);

    let global = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .build();
    global.add_css_class("error");
    global.set_visible(false);
    body.append(&global);

    let list = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
    let scroller = gtk::ScrolledWindow::new();
    // The rows scroll sideways when the dialog is narrower than their names,
    // chips and buttons (M2e r1), so the dialog itself can stay inside the
    // window.
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_width(false);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&body));
    body.append(&list);

    let editor = Rc::new(Editor {
        ui: Rc::downgrade(ui),
        state: ui.state().clone(),
        scale,
        list,
        scroller: scroller.clone(),
        search: search.clone(),
        global,
        capturing: RefCell::new(None),
        notice: RefCell::new(None),
        focus: RefCell::new(None),
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(&editor);
    keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
        Some(editor) => editor.key_pressed(key, state),
        None => glib::Propagation::Proceed,
    });

    {
        let editor = Rc::downgrade(&editor);
        search.connect_search_changed(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.rebuild();
            }
        });
    }

    editor.rebuild();
    (scroller, editor, keys)
}

/// A Reset All button for the Settings header.
pub(crate) fn reset_all_button(editor: &Rc<Editor>) -> gtk::Button {
    let button = gtk::Button::with_label("Reset All");
    button.set_tooltip_text(Some("Restore every bindable command's default shortcuts"));
    button.add_css_class("destructive-action");
    let editor = editor.clone();
    button.connect_clicked(move |_| editor.confirm_reset_all());
    button
}

/// The debug-only live-run hook: drive one Add and one key through the same
/// handler the dialog uses. `GIMBAL_TEXT_TEST_CAPTURES` names
/// `command=accelerator` pairs; CLAUDE.md forbids injecting real keys, so the
/// Broadway run uses this to log two captures in a row.
#[cfg(debug_assertions)]
pub(crate) fn test_capture(editor: &Rc<Editor>, command: &str, accelerator: &str) {
    let Some((key, modifiers)) = gtk::accelerator_parse(accelerator) else {
        crate::log!("shortcuts", "test capture cannot parse {accelerator}");
        return;
    };
    editor.begin_capture(command);
    let _ = editor.key_pressed(key, modifiers);
}

impl Editor {
    fn key_pressed(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let Some(command) = self.capturing.borrow().clone() else {
            return glib::Propagation::Proceed;
        };

        match capture(key, state, gtk::accelerator_get_default_mod_mask()) {
            Capture::Ignore => glib::Propagation::Stop,
            Capture::Cancel => {
                self.cancel_capture();
                glib::Propagation::Stop
            }
            Capture::Refused(text) => {
                *self.notice.borrow_mut() = Some(Notice::Refused {
                    command,
                    text: text.to_string(),
                });
                self.rebuild();
                glib::Propagation::Stop
            }
            Capture::Allowed { key, modifiers } => {
                let accelerator =
                    ordered_accelerator(gtk::accelerator_name(key, modifiers).as_str());
                crate::log!("shortcuts", "captured {accelerator}");
                *self.capturing.borrow_mut() = None;
                self.finish_capture(&command, accelerator);
                glib::Propagation::Stop
            }
        }
    }

    fn finish_capture(self: &Rc<Self>, command: &str, accelerator: String) {
        *self.capturing.borrow_mut() = None;
        self.state.restore_shortcuts();
        *self.focus.borrow_mut() = Some((command.to_string(), FocusPlace::Row));
        let config = self.state.config();
        if let Some(other) = conflict(&config, command, &accelerator) {
            drop(config);
            *self.notice.borrow_mut() = Some(Notice::Conflict {
                command: command.to_string(),
                accelerator,
                other,
            });
            self.rebuild();
            return;
        }
        drop(config);
        self.dispatch(
            "shortcut.set",
            Invocation::new("shortcut.set")
                .arg("accelerator", accelerator)
                .arg("command", command),
        );
    }

    fn begin_capture(self: &Rc<Self>, command: &str) {
        self.state.suspend_shortcuts();
        *self.capturing.borrow_mut() = Some(command.to_string());
        *self.notice.borrow_mut() = None;
        *self.focus.borrow_mut() = Some((command.to_string(), FocusPlace::Prompt));
        crate::log!("shortcuts", "capturing for {command}");
        self.rebuild();
    }

    fn cancel_capture(self: &Rc<Self>) {
        let command = self.capturing.borrow_mut().take();
        self.state.restore_shortcuts();
        *self.notice.borrow_mut() = None;
        if let Some(command) = command {
            *self.focus.borrow_mut() = Some((command, FocusPlace::Row));
        }
        self.rebuild();
    }

    /// The dialog is closing: a capture that never finished must still put the
    /// application accelerators back (M2e r2).
    pub(crate) fn abandon_capture(&self) {
        self.capturing.borrow_mut().take();
        self.state.restore_shortcuts();
    }

    fn cancel_notice(self: &Rc<Self>) {
        *self.notice.borrow_mut() = None;
        self.rebuild();
    }

    fn remove(self: &Rc<Self>, accelerator: &str) {
        self.dispatch(
            "shortcut.remove",
            Invocation::new("shortcut.remove").arg("accelerator", accelerator),
        );
    }

    fn reset(self: &Rc<Self>, command: &str) {
        self.dispatch(
            "shortcut.reset",
            Invocation::new("shortcut.reset").arg("command", command),
        );
    }

    fn confirm_reset_all(self: &Rc<Self>) {
        let dialog = adw::AlertDialog::new(
            Some("Reset every shortcut?"),
            Some(
                "Every bindable command goes back to its default keys. Hand-written entries for \
                 commands this editor does not list stay as they are.",
            ),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset All")]);
        dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let editor = self.clone();
        dialog.choose(
            Some(ui.gtk_window()),
            None::<&gtk::gio::Cancellable>,
            move |response| {
                if response.as_str() == "reset" {
                    editor.dispatch("shortcut.reset-all", Invocation::new("shortcut.reset-all"));
                }
            },
        );
    }

    fn dispatch(self: &Rc<Self>, command: &str, invocation: Invocation) {
        self.state.dispatch(Caller::Ui, invocation);
        *self.notice.borrow_mut() = None;
        self.rebuild();
        crate::log!("shortcut", "editor ran {command}");
    }

    fn rebuild(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }

        let config = self.state.config();
        let query = self.search.text().to_string();
        let notice = self.notice.borrow().clone();

        let global_text = String::new();
        self.global.set_text(&global_text);
        self.global.set_visible(false);

        let active = self.capturing.borrow().clone().or_else(|| match &notice {
            Some(Notice::Refused { command, .. }) | Some(Notice::Conflict { command, .. }) => {
                Some(command.clone())
            }
            None => None,
        });
        let live = self.state.desktop_keys();
        let mut reveal: Option<gtk::Widget> = None;
        let mut rows = 0;
        let focus = self.focus.borrow().clone();
        let bindable = command::bindable_commands();
        for group in Group::ALL {
            let mut commands: Vec<&'static str> = bindable
                .iter()
                .copied()
                .filter(|command| group_for(command) == group)
                .filter(|command| {
                    let name = name_for(command).unwrap_or(command);
                    let accelerators = shortcuts_for(&config, command);
                    let borrowed: Vec<&str> = accelerators.iter().map(String::as_str).collect();
                    matches(&query, name, &borrowed)
                })
                .collect();
            if commands.is_empty() {
                continue;
            }
            commands.sort_by_key(|command| name_for(command).unwrap_or(command).to_lowercase());
            rows += commands.len();

            let heading = gtk::Label::builder()
                .label(group.title())
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .build();
            heading.add_css_class("heading");
            heading.set_margin_top(scaled(GAP_S, self.scale));
            self.list.append(&heading);
            for command in commands {
                let place = focus
                    .as_ref()
                    .filter(|(target, _)| target == command)
                    .map(|(_, place)| *place);
                if place.is_some() {
                    *self.focus.borrow_mut() = None;
                }
                let row = self.row(&config, command, notice.as_ref(), place, live);
                self.list.append(&row);
                if Some(command) == active.as_deref() {
                    reveal = Some(row);
                }
            }
        }
        // An unserved request (the row was filtered out) must not fire on a
        // later rebuild.
        *self.focus.borrow_mut() = None;

        if let Some(row) = reveal {
            self.reveal(&row);
        }

        if rows == 0 {
            let empty = gtk::Label::builder()
                .label("No shortcut matches that search.")
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .build();
            empty.add_css_class("dim-label");
            self.list.append(&empty);
        }
    }

    /// Scroll so the whole row is in view, its message line included. A new
    /// row has no size until a frame lays it out, so this waits for one.
    fn reveal(&self, row: &gtk::Widget) {
        let list = self.list.clone();
        let adjustment = self.scroller.vadjustment();
        let ticks = std::cell::Cell::new(0);
        row.add_tick_callback(move |row, _| {
            ticks.set(ticks.get() + 1);
            if row.width() <= 0 || row.height() <= 0 {
                return if ticks.get() < 10 {
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                };
            }
            if let Some(bounds) = row.compute_bounds(&list) {
                let top = f64::from(bounds.y());
                let bottom = top + f64::from(bounds.height());
                let page = adjustment.page_size();
                let mut value = adjustment.value();
                if value + page < bottom {
                    value = bottom - page;
                }
                if value > top {
                    value = top;
                }
                adjustment.set_value(value);
            }
            glib::ControlFlow::Break
        });
    }

    fn row(
        self: &Rc<Self>,
        config: &Config,
        command: &'static str,
        notice: Option<&Notice>,
        focus: Option<FocusPlace>,
        live: &[gt_core::desktop_keys::KeyBind],
    ) -> gtk::Widget {
        let outer = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S / 2.0, self.scale));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, scaled(GAP_S, self.scale));
        line.set_margin_top(scaled(GAP_S / 4.0, self.scale));
        line.set_margin_bottom(scaled(GAP_S / 4.0, self.scale));

        let name = gtk::Label::builder()
            .label(name_for(command).unwrap_or(command))
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .build();
        name.add_css_class("gl-shortcut-name");
        line.append(&name);

        let shortcuts = shortcuts_for(config, command);
        let capturing = self.capturing.borrow().as_deref() == Some(command);
        if capturing {
            let prompt = gtk::Label::builder()
                .label("Press the new shortcut…")
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .build();
            prompt.add_css_class("accent");
            line.append(&prompt);
            let cancel = gtk::Button::with_label("Cancel");
            cancel.set_valign(gtk::Align::Center);
            let editor = Rc::downgrade(self);
            cancel.connect_clicked(move |_| {
                if let Some(editor) = editor.upgrade() {
                    editor.cancel_capture();
                }
            });
            line.append(&cancel);
            outer.append(&line);
            outer.append(&self.notice_widget(command, notice));
            outer.append(&self.desktop_warnings(&shortcuts, live));
            // Every rebuild while capturing puts focus back on the prompt, so
            // the dialog's capture controller keeps seeing the keys (M2e r1).
            let target = cancel;
            glib::idle_add_local_once(move || {
                target.grab_focus();
            });
            return outer.upcast();
        }

        let chips = gtk::Box::new(
            gtk::Orientation::Horizontal,
            scaled(GAP_S / 2.0, self.scale),
        );
        if shortcuts.is_empty() {
            let none = gtk::Label::builder()
                .label("Not set")
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .build();
            none.add_css_class("dim-label");
            chips.append(&none);
        } else {
            for accelerator in &shortcuts {
                let chip = gtk::Box::new(
                    gtk::Orientation::Horizontal,
                    scaled(GAP_S / 4.0, self.scale),
                );
                chip.add_css_class("gl-shortcut-chip");
                let caps = gtk::Box::new(
                    gtk::Orientation::Horizontal,
                    scaled(GAP_S / 2.0, self.scale),
                );
                for part in chip_parts(accelerator) {
                    let key = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    key.add_css_class("gl-shortcut-key");
                    key.set_valign(gtk::Align::Center);
                    key.append(&gtk::Label::new(Some(&part)));
                    caps.append(&key);
                }
                chip.append(&caps);
                let remove = gtk::Button::from_icon_name("window-close-symbolic");
                remove.add_css_class("flat");
                remove.set_valign(gtk::Align::Center);
                remove.set_tooltip_text(Some("Remove this shortcut"));
                remove.update_property(&[gtk::accessible::Property::Label("Remove this shortcut")]);
                let editor = Rc::downgrade(self);
                let accelerator = accelerator.clone();
                remove.connect_clicked(move |_| {
                    if let Some(editor) = editor.upgrade() {
                        editor.remove(&accelerator);
                    }
                });
                chip.append(&remove);
                chips.append(&chip);
            }
        }
        line.append(&chips);

        let add = gtk::Button::with_label("Add");
        add.set_valign(gtk::Align::Center);
        add.set_tooltip_text(Some("Add a shortcut"));
        let editor = Rc::downgrade(self);
        add.connect_clicked(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.begin_capture(command);
            }
        });
        line.append(&add);
        if focus == Some(FocusPlace::Row) {
            let target = add.clone();
            glib::idle_add_local_once(move || {
                target.grab_focus();
            });
        }

        if differs_from_defaults(config, command) {
            let reset = gtk::Button::with_label("Reset");
            reset.set_valign(gtk::Align::Center);
            reset.set_tooltip_text(Some("Restore this command's default shortcuts"));
            let editor = Rc::downgrade(self);
            let command = command.to_string();
            reset.connect_clicked(move |_| {
                if let Some(editor) = editor.upgrade() {
                    editor.reset(&command);
                }
            });
            line.append(&reset);
        }

        outer.append(&line);
        outer.append(&self.notice_widget(command, notice));
        outer.append(&self.desktop_warnings(&shortcuts, live));
        outer.upcast()
    }

    /// The warning lines under a row, one per distinct desktop-owned key. A
    /// row built from an old override therefore still says why it is dead when
    /// Settings opens (M4a).
    fn desktop_warnings(
        &self,
        shortcuts: &[String],
        live: &[gt_core::desktop_keys::KeyBind],
    ) -> gtk::Widget {
        let boxed = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S / 4.0, self.scale));
        let mut seen: Vec<String> = Vec::new();
        for accelerator in shortcuts {
            let Some(text) = gt_core::desktop_keys::warning(accelerator, live) else {
                continue;
            };
            if !seen.contains(&text) {
                seen.push(text.clone());
                crate::log!("shortcuts", "desktop warning: {text}");
                let label = gtk::Label::builder()
                    .label(text)
                    .wrap(true)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .build();
                label.add_css_class("gl-shortcut-warning");
                boxed.append(&label);
            }
        }
        if seen.is_empty() {
            boxed.set_visible(false);
        }
        boxed.upcast()
    }

    fn notice_widget(self: &Rc<Self>, command: &str, notice: Option<&Notice>) -> gtk::Widget {
        let Some(notice) = notice else {
            let empty = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            empty.set_visible(false);
            return empty.upcast();
        };

        match notice {
            Notice::Refused {
                command: target,
                text,
            } if target == command => {
                let label = gtk::Label::builder()
                    .label(text)
                    .wrap(true)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .build();
                label.add_css_class("error");
                label.upcast()
            }
            Notice::Conflict {
                command: target,
                accelerator,
                other,
            } if target == command => {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, scaled(GAP_S, self.scale));
                let text = format!(
                    "{} is used by {}",
                    key_label(accelerator),
                    display_command(other)
                );
                let label = gtk::Label::builder()
                    .label(text)
                    .wrap(true)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                label.add_css_class("error");
                line.append(&label);

                let replace = gtk::Button::with_label("Replace");
                replace.add_css_class("destructive-action");
                replace.set_valign(gtk::Align::Center);
                line.append(&replace);
                let cancel = gtk::Button::with_label("Cancel");
                cancel.set_valign(gtk::Align::Center);
                line.append(&cancel);

                let editor = Rc::downgrade(self);
                let command = command.to_string();
                let accelerator = accelerator.clone();
                replace.connect_clicked(move |_| {
                    let Some(editor) = editor.upgrade() else {
                        return;
                    };
                    editor.dispatch(
                        "shortcut.set",
                        Invocation::new("shortcut.set")
                            .arg("accelerator", accelerator.clone())
                            .arg("command", command.clone()),
                    );
                });
                let editor = Rc::downgrade(self);
                cancel.connect_clicked(move |_| {
                    if let Some(editor) = editor.upgrade() {
                        editor.cancel_notice();
                    }
                });
                line.upcast()
            }
            _ => {
                let empty = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                empty.set_visible(false);
                empty.upcast()
            }
        }
    }
}

impl Drop for Editor {
    /// A dialog destroyed mid-capture never emits the closing hook; the drop
    /// guard still restores the accelerators (M2e r2).
    fn drop(&mut self) {
        if self.capturing.borrow().is_some() {
            self.state.restore_shortcuts();
        }
    }
}

/// An accelerator as a person reads it, for the conflict sentence.
fn key_label(accelerator: &str) -> String {
    let accelerator = ordered_accelerator(accelerator);
    gtk::accelerator_parse(&accelerator)
        .map(|(key, modifiers)| gtk::accelerator_get_label(key, modifiers).to_string())
        .unwrap_or(accelerator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::State;
    use std::collections::BTreeSet;

    fn settle(done: impl Fn() -> bool) {
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            while context.pending() {
                let _ = context.iteration(false);
            }
            if done() || std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn mask() -> gdk::ModifierType {
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::SHIFT_MASK
    }

    #[test]
    fn a_letter_needs_ctrl_alt_or_super() {
        assert_eq!(
            capture(gdk::Key::a, gdk::ModifierType::empty(), mask()),
            Capture::Refused(PRINTABLE_REFUSAL)
        );
        assert_eq!(
            capture(gdk::Key::a, gdk::ModifierType::SHIFT_MASK, mask()),
            Capture::Refused(PRINTABLE_REFUSAL)
        );
        assert!(matches!(
            capture(gdk::Key::a, gdk::ModifierType::CONTROL_MASK, mask()),
            Capture::Allowed { .. }
        ));
        assert!(matches!(
            capture(gdk::Key::a, gdk::ModifierType::SUPER_MASK, mask()),
            Capture::Allowed { .. }
        ));
    }

    #[test]
    fn shift_is_kept_and_the_keyval_is_lowercased() {
        let result = capture(
            gdk::Key::B,
            gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK,
            mask(),
        );
        let Capture::Allowed { key, modifiers } = result else {
            panic!("Ctrl+Shift+B is a valid shortcut: {result:?}");
        };
        assert_eq!(key, gdk::Key::b);
        assert!(modifiers.contains(gdk::ModifierType::CONTROL_MASK));
        assert!(modifiers.contains(gdk::ModifierType::SHIFT_MASK));
    }

    #[test]
    fn escape_and_backspace_cancel_and_lone_modifiers_wait() {
        assert_eq!(
            capture(gdk::Key::Escape, gdk::ModifierType::empty(), mask()),
            Capture::Cancel
        );
        assert_eq!(
            capture(gdk::Key::BackSpace, gdk::ModifierType::CONTROL_MASK, mask()),
            Capture::Cancel
        );
        for key in [
            gdk::Key::Control_L,
            gdk::Key::Shift_R,
            gdk::Key::Alt_L,
            gdk::Key::Super_L,
            gdk::Key::Caps_Lock,
        ] {
            assert_eq!(
                capture(key, gdk::ModifierType::empty(), mask()),
                Capture::Ignore,
                "{key:?} is a lone modifier"
            );
        }
    }

    #[test]
    fn tab_and_return_need_a_command_modifier() {
        for key in [gdk::Key::Tab, gdk::Key::Return, gdk::Key::KP_Enter] {
            assert_eq!(
                capture(key, gdk::ModifierType::empty(), mask()),
                Capture::Refused(TAB_REFUSAL)
            );
            assert!(matches!(
                capture(key, gdk::ModifierType::ALT_MASK, mask()),
                Capture::Allowed { .. }
            ));
        }
    }

    #[test]
    fn bare_function_editing_arrow_and_media_keys_are_allowed() {
        for key in [
            gdk::Key::F6,
            gdk::Key::F35,
            gdk::Key::Delete,
            gdk::Key::Insert,
            gdk::Key::Home,
            gdk::Key::End,
            gdk::Key::Page_Up,
            gdk::Key::Page_Down,
            gdk::Key::Left,
            gdk::Key::Right,
            gdk::Key::Up,
            gdk::Key::Down,
            gdk::Key::AudioPlay,
            gdk::Key::AudioMute,
            gdk::Key::MonBrightnessUp,
        ] {
            assert!(
                matches!(
                    capture(key, gdk::ModifierType::empty(), mask()),
                    Capture::Allowed { .. }
                ),
                "{key:?} should be allowed with no modifier"
            );
        }
    }

    #[test]
    fn other_named_keys_need_a_modifier() {
        for key in [gdk::Key::Print, gdk::Key::Help, gdk::Key::Menu] {
            assert_eq!(
                capture(key, gdk::ModifierType::empty(), mask()),
                Capture::Refused(BARE_REFUSAL)
            );
            assert!(matches!(
                capture(key, gdk::ModifierType::CONTROL_MASK, mask()),
                Capture::Allowed { .. }
            ));
        }
    }

    #[test]
    fn the_search_matches_names_and_keys() {
        assert!(matches("", "Back", &["<Alt>Left"]));
        assert!(matches("back", "Back", &["<Alt>Left"]));
        assert!(matches("alt", "Back", &["<Alt>Left"]));
        assert!(matches("left", "Back", &["<Alt>Left"]));
        assert!(matches("ctrl", "New tab", &["<Control>t"]));
        assert!(!matches("paste", "Back", &["<Alt>Left"]));
    }

    #[test]
    fn every_bindable_command_has_exactly_one_name_and_no_extra_names() {
        let bindable: BTreeSet<&str> = command::bindable_commands().into_iter().collect();
        let named: BTreeSet<&str> = NAMES.iter().map(|(command, _)| *command).collect();
        assert_eq!(
            named, bindable,
            "NAMES must list exactly the bindable commands"
        );

        let mut labels = BTreeSet::new();
        for (command, label) in NAMES {
            assert!(!label.is_empty(), "{command} has no readable name");
            assert!(labels.insert(*label), "{label} is used twice");
            assert!(
                !label.contains('.'),
                "{label} looks like a raw command name"
            );
        }
    }

    #[test]
    fn a_row_differs_when_a_default_is_removed_or_stolen() {
        let defaults = Config::default();
        assert!(!differs_from_defaults(&defaults, "view.sidebar"));

        let mut removed = Config::default();
        removed.shortcuts.insert("view.sidebar".into(), Vec::new());
        assert!(differs_from_defaults(&removed, "view.sidebar"));

        let mut stolen = Config::default();
        stolen
            .shortcuts
            .insert("view.sidebar".into(), vec!["F7".into()]);
        assert!(differs_from_defaults(&stolen, "view.sidebar"));
    }

    #[test]
    fn the_editor_groups_commands_by_their_area() {
        assert_eq!(group_for("tab.new"), Group::Tabs);
        assert_eq!(group_for("file.save"), Group::Files);
        assert_eq!(group_for("split.focus-left"), Group::Splits);
        assert_eq!(group_for("view.sidebar"), Group::View);
        assert_eq!(group_for("spell.enabled"), Group::Spelling);
        assert_eq!(group_for("app.settings"), Group::App);
    }

    #[test]
    fn a_written_accelerator_uses_gnome_modifier_order() {
        assert_eq!(
            ordered_accelerator("<Shift><Control>r"),
            "<Control><Shift>r"
        );
        assert_eq!(
            ordered_accelerator("<Super><Shift><Alt><Control>k"),
            "<Control><Alt><Shift><Super>k"
        );
        assert_eq!(ordered_accelerator("<Primary>t"), "<Control>t");
        assert_eq!(ordered_accelerator("<Control>q"), "<Control>q");
        assert_eq!(ordered_accelerator("F9"), "F9");
        // A different spelling still compares as the same shortcut.
        assert!(same_accelerator(
            "<Shift><Control>r",
            &ordered_accelerator("<Shift><Control>r")
        ));
    }

    #[gtk::test]
    fn a_chip_lists_ctrl_before_shift() {
        assert_eq!(chip_parts("<Shift><Control>r"), ["Ctrl", "Shift", "R"]);
        assert_eq!(
            chip_parts("<Super><Shift><Alt><Control>k"),
            ["Ctrl", "Alt", "Shift", "Super", "K"]
        );
        assert_eq!(chip_parts("F9"), ["F9"]);
    }

    #[test]
    fn a_conflict_names_the_command_that_already_has_the_key() {
        let config = Config::default();
        assert_eq!(
            conflict(&config, "view.sidebar", "<Control>q").as_deref(),
            Some("app.quit")
        );
        // Its own key is not a conflict with itself.
        assert_eq!(conflict(&config, "app.quit", "<Control>q"), None);
        // A different spelling of the same keys is the same conflict.
        assert_eq!(
            conflict(&config, "view.sidebar", "<Shift><Control>s").as_deref(),
            Some("file.save-as")
        );
        // A free key is free.
        assert_eq!(conflict(&config, "view.sidebar", "<Control><Alt>k"), None);
        // A removed key no longer conflicts.
        let mut removed = Config::default();
        removed.shortcuts.insert("app.quit".into(), Vec::new());
        assert_eq!(conflict(&removed, "view.sidebar", "<Control>q"), None);
    }

    #[test]
    fn every_default_shortcut_names_a_bindable_command() {
        let bindable: BTreeSet<&str> = command::bindable_commands().into_iter().collect();
        for (accelerator, hotkey) in default_shortcuts_table() {
            assert!(
                bindable.contains(hotkey),
                "default key {accelerator} binds {hotkey}, which is not bindable"
            );
        }
    }

    /// M2e r2: a bound key must reach the capture, not run its command. The
    /// application accelerators are cleared for the whole capture and put back
    /// when it ends.
    #[gtk::test]
    fn capturing_a_bound_key_suspends_the_application_accelerators() {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.TestCapture")
            .build();
        let state = State::new(&application);
        // Keep a developer's real recovery buffers out of the test window.
        let _ = state.take_recovery();
        let ui = EditorWindow::new(&state, &application);
        let (body, editor, keys) = page(&ui);

        let dialog = adw::Dialog::new();
        dialog.set_child(Some(&body));
        dialog.add_controller(keys.clone());
        dialog.present(None::<&gtk::Widget>);
        settle(|| dialog.is_realized());

        let bound = state.config().accelerators("view.sidebar");
        let accelerator = bound.first().expect("the sidebar has a default key");
        let (key, modifiers) = gtk::accelerator_parse(accelerator).expect("a parsable default");
        let action = "app.view-sidebar";
        let installed: Vec<String> = application
            .accels_for_action(action)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(!installed.is_empty(), "the sidebar starts with a key");

        let sidebar_before = state.config().sidebar_visible;
        editor.begin_capture("file.dismiss-notice");
        assert!(
            application.accels_for_action(action).is_empty(),
            "every application accelerator is cleared while capturing"
        );

        // The same signal the dialog's Capture-phase controller receives.
        let handled = keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &modifiers]);
        assert!(handled, "the dialog takes the key");
        assert_eq!(
            state.config().sidebar_visible,
            sidebar_before,
            "view.sidebar must not run"
        );
        assert!(
            editor.capturing.borrow().is_none(),
            "the bound key was captured"
        );
        assert!(
            matches!(
                editor.notice.borrow().as_ref(),
                Some(Notice::Conflict { other, .. }) if other == "view.sidebar"
            ),
            "the conflict names the sidebar"
        );
        let restored: Vec<String> = application
            .accels_for_action(action)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(restored, installed, "the accelerators are back");

        dialog.close();
    }

    fn default_shortcuts_table() -> Vec<(&'static str, &'static str)> {
        let mut out = Vec::new();
        for command in command::bindable_commands() {
            for accelerator in default_shortcuts(command) {
                out.push((*accelerator, command));
            }
        }
        out
    }

    fn labels_under(widget: &gtk::Widget) -> Vec<String> {
        let mut labels = Vec::new();
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(label) = current.downcast_ref::<gtk::Label>() {
                labels.push(label.label().to_string());
            }
            labels.extend(labels_under(&current));
            child = current.next_sibling();
        }
        labels
    }

    const DESKTOP_WARNING: &str =
        "Your desktop uses this key (Mango: resize window), so Gimbal Text won't receive it.";

    #[gtk::test]
    fn a_captured_desktop_key_shows_the_warning_and_is_saved() {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.TestDesktopKey")
            .build();
        let state = State::new(&application);
        let _ = state.take_recovery();
        let ui = EditorWindow::new(&state, &application);
        let (body, editor, keys) = page(&ui);
        let dialog = adw::Dialog::new();
        dialog.set_child(Some(&body));
        dialog.add_controller(keys.clone());
        dialog.present(None::<&gtk::Widget>);
        settle(|| dialog.is_realized());

        editor.begin_capture("file.dismiss-notice");
        let (key, modifiers) =
            gtk::accelerator_parse("<Control><Alt>Up").expect("a parsable desktop key");
        let handled = keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &modifiers]);
        assert!(handled, "the dialog takes the key");
        assert!(editor.capturing.borrow().is_none());
        assert_eq!(
            state.config().accelerators("file.dismiss-notice"),
            ["<Control><Alt>Up"],
            "the binding is still saved"
        );
        let labels = labels_under(body.upcast_ref::<gtk::Widget>());
        assert!(
            labels.iter().any(|label| label == DESKTOP_WARNING),
            "{labels:?}"
        );
        dialog.close();
    }

    /// The page's rows and search field held the editor, and it held them, so
    /// neither went when Settings closed.
    #[gtk::test]
    fn the_editor_goes_with_its_page() {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.TestEditorGoes")
            .build();
        let state = State::new(&application);
        let _ = state.take_recovery();
        // A row with Reset.
        state.set_shortcut("<Control><Alt>F9", "file.reload");
        let ui = EditorWindow::new(&state, &application);
        // Once while a row waits for a key, once with a conflict to answer.
        for conflict in [false, true] {
            let (body, editor, keys) = page(&ui);
            editor.begin_capture("file.dismiss-notice");
            if conflict {
                let accelerator = state.config().accelerators("view.sidebar").remove(0);
                let (key, modifiers) = gtk::accelerator_parse(&accelerator).expect("a key");
                let _ = editor.key_pressed(key, modifiers);
                assert!(editor.notice.borrow().is_some());
            }
            let weak = Rc::downgrade(&editor);
            drop((body, editor, keys));
            settle(|| weak.upgrade().is_none());
            assert!(weak.upgrade().is_none(), "conflict {conflict}");
        }
        assert!(
            !application.accels_for_action("app.view-sidebar").is_empty(),
            "the keys are back after a capture that never ended"
        );
    }

    #[gtk::test]
    fn a_saved_desktop_key_warns_when_the_page_opens() {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.TestDesktopKeyOpen")
            .build();
        let state = State::new(&application);
        let _ = state.take_recovery();
        state.set_shortcut("<Control><Alt>Up", "file.reload");
        let ui = EditorWindow::new(&state, &application);
        let (body, _editor, _keys) = page(&ui);
        let labels = labels_under(body.upcast_ref::<gtk::Widget>());
        assert!(
            labels.iter().any(|label| label == DESKTOP_WARNING),
            "{labels:?}"
        );
    }
}
