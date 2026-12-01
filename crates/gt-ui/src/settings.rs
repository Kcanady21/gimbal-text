// SPDX-License-Identifier: GPL-3.0-or-later
//! M2e: the Settings dialog.
//!
//! Every control dispatches an existing (or M2e's named) command through
//! `State`; the dialog never writes `config.toml` itself. The Appearance and
//! Editor rows reuse the widgets the ☰ menu used before M2e.

use std::rc::Rc;

use adw::prelude::*;
use gtk::pango;

use crate::header::{SizeKind, gap_row, opacity_row, size_row};
use crate::look::tokens::{GAP_L, GAP_M, GAP_S, scaled};
use crate::shortcuts;
use crate::title_bar::compositor_draws_title_bars;
use crate::window::EditorWindow;
use gt_core::command::{Caller, Invocation};
use gt_core::config::{READING_COLORS, READING_GRAY, READING_PAPER, READING_THEME};

/// The dialog's design width and height at scale 1.00. Both are clamped to the
/// window, so the dialog always fits and its own pages scroll.
const DESIGN_W: f64 = 760.0;
const DESIGN_H: f64 = 640.0;

/// The page switcher's labels, in page order. `page_names` keeps the stack's
/// names in step with them.
const PAGES: [(&str, &str); 5] = [
    ("appearance", "Appearance"),
    ("editor", "Editor"),
    ("files", "Files"),
    ("window", "Window"),
    ("shortcuts", "Shortcuts"),
];

/// Open Settings for this window. With `GIMBAL_TEXT_TEST_SETTINGS=<page>` a
/// debug build opens it on that page, for the Broadway live run.
pub fn show(ui: &Rc<EditorWindow>) -> adw::Dialog {
    #[cfg(debug_assertions)]
    let page = std::env::var("GIMBAL_TEXT_TEST_SETTINGS").ok();
    #[cfg(not(debug_assertions))]
    let page: Option<String> = None;
    show_on(ui, page.as_deref())
}

/// Open Settings, optionally on one named page.
pub fn show_on(ui: &Rc<EditorWindow>, start: Option<&str>) -> adw::Dialog {
    let state = ui.state().clone();
    let scale = state.scale();
    let window = ui.gtk_window();
    let max_w = (f64::from(window.width()) - f64::from(scaled(GAP_M, scale)) * 2.0).max(320.0);
    let max_h = (f64::from(window.height()) - f64::from(scaled(GAP_M, scale)) * 2.0).max(240.0);

    let dialog = adw::Dialog::new();
    dialog.set_title("Settings");
    dialog.add_css_class("gl-settings-dialog");
    dialog.set_content_width((scaled(DESIGN_W, scale) as f64).min(max_w) as i32);
    dialog.set_content_height((scaled(DESIGN_H, scale) as f64).min(max_h) as i32);

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    let stack = adw::ViewStack::new();
    let (switcher_scroll, switcher_row, switcher_buttons) = settings_switcher(&stack);
    header.set_title_widget(Some(&switcher_scroll));
    toolbar.add_top_bar(&header);

    let appearance = page(scale);
    appearance.box_.append(&section_label("Sizes"));
    appearance.box_.append(&size_row(ui, SizeKind::Scale));
    appearance.box_.append(&size_row(ui, SizeKind::UiText));
    appearance.box_.append(&size_row(ui, SizeKind::Editor));
    appearance.box_.append(&gap_row(ui));
    appearance.box_.append(&section_label("Window"));
    appearance.box_.append(&opacity_row(ui));
    appearance.box_.append(&section_label("Reading"));
    let scheme = scheme_dropdown(ui);
    let scheme_dropdown = scheme.clone();
    appearance
        .box_
        .append(&reading_segments(ui, scheme_dropdown));
    appearance.box_.append(&scheme);
    appearance.box_.append(&section_label("Fonts"));
    appearance.box_.append(&font_row(ui, false));
    appearance.box_.append(&font_row(ui, true));

    let editor = page(scale);
    editor.box_.append(&section_label("View"));
    editor.box_.append(&wrap_row(ui));
    editor.box_.append(&switch_row(
        ui,
        "Show Whitespace",
        |config| config.show_whitespace,
        "view.show-whitespace",
    ));
    editor.box_.append(&switch_row(
        ui,
        "Line Numbers",
        |config| config.line_numbers,
        "view.line-numbers",
    ));
    editor.box_.append(&switch_row(
        ui,
        "Vim Mode",
        |config| config.vim_mode,
        "view.vim-mode",
    ));
    editor.box_.append(&section_label("Spelling"));
    editor.box_.append(&switch_row(
        ui,
        "Spell Checking",
        |config| config.spelling,
        "spell.enabled",
    ));
    editor.box_.append(&spell_language_row(ui));
    editor.box_.append(&section_label("On Save"));
    editor.box_.append(&switch_row(
        ui,
        "Trim Trailing Spaces",
        |config| config.trim_trailing_spaces,
        "view.trim-trailing-spaces",
    ));
    editor.box_.append(&final_newline_row(ui));
    editor.box_.append(&switch_row(
        ui,
        "Format on Save",
        |config| config.format_on_save,
        "editor.format-on-save",
    ));
    editor.box_.append(&section_label("Completion"));
    editor.box_.append(&completion_trigger_row(ui));
    editor.box_.append(&switch_row(
        ui,
        "Word Completion",
        |config| config.word_completion,
        "editor.word-completion",
    ));
    editor.box_.append(&section_label("Language Servers"));
    editor.box_.append(&lsp_rows(ui, scale));
    editor.box_.append(&note(
        "Edit a server's command or settings in config.toml; Restart applies an edit.",
    ));

    let files = page(scale);
    files.box_.append(&switch_row(
        ui,
        "Show Ignored Files",
        |config| config.show_ignored,
        "view.show-ignored",
    ));
    files.box_.append(&switch_row(
        ui,
        "Project Sidebar",
        |config| config.sidebar_visible,
        "view.sidebar",
    ));
    files.box_.append(&switch_row(
        ui,
        "Restore the Last Session at Start",
        |config| config.restore_session,
        "view.restore-session",
    ));
    files.box_.append(&note(
        "Sessions keep saving either way; this only changes what opens at start.",
    ));

    let window_page = page(scale);
    window_page.box_.append(&title_bar_page(ui));

    let (shortcut_body, editor_shortcuts, keys) = shortcuts::page(ui);
    dialog.add_controller(keys);
    {
        let editor = editor_shortcuts.clone();
        dialog.connect_closed(move |_| editor.abandon_capture());
    }
    let shortcut_page = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
    let margin = scaled(GAP_L, scale);
    shortcut_page.set_margin_top(margin);
    shortcut_page.set_margin_bottom(margin);
    shortcut_page.set_margin_start(margin);
    shortcut_page.set_margin_end(margin);
    shortcut_page.append(&shortcuts::reset_all_button(&editor_shortcuts));
    shortcut_page.append(&shortcut_body);

    stack.add_titled(&appearance.scroller, Some("appearance"), "Appearance");
    stack.add_titled(&editor.scroller, Some("editor"), "Editor");
    stack.add_titled(&files.scroller, Some("files"), "Files");
    stack.add_titled(&window_page.scroller, Some("window"), "Window");
    stack.add_titled(&shortcut_page, Some("shortcuts"), "Shortcuts");
    toolbar.set_content(Some(&stack));
    dialog.set_child(Some(&toolbar));

    #[cfg(debug_assertions)]
    if let Some(name) = start {
        if let Some((_, button)) = switcher_buttons.iter().find(|(page, _)| *page == name) {
            button.set_active(true);
        }
        stack.set_visible_child_name(name);
    }
    #[cfg(not(debug_assertions))]
    let _ = (start, &switcher_buttons);

    let parent: gtk::Widget = ui.gtk_window().clone().upcast();
    log_switcher(&dialog, &switcher_row, &switcher_scroll);
    dialog.present(Some(&parent));
    #[cfg(debug_assertions)]
    debug_captures(&editor_shortcuts);
    crate::log!(
        "settings",
        "opened (the desktop {} offer a title bar)",
        if compositor_draws_title_bars() {
            "can"
        } else {
            "cannot"
        }
    );
    dialog
}

/// Test access: the dialog's stack, so a future widget test can walk pages.
#[cfg(test)]
pub(crate) fn page_names() -> Vec<&'static str> {
    PAGES.iter().map(|(name, _)| *name).collect()
}

/// The header's page switcher: Gimbal Text's own `gl-segment` row, with labels
/// only so no page gets libadwaita's stand-in icon. It scrolls sideways when
/// the dialog is too narrow for every label (M2e r1), so a label is never cut
/// off; the row keeps its natural width inside the scroller.
fn settings_switcher(
    stack: &adw::ViewStack,
) -> (
    gtk::ScrolledWindow,
    gtk::Box,
    Vec<(&'static str, gtk::ToggleButton)>,
) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("gl-segments");
    row.add_css_class("gl-settings-switcher");
    let mut group: Option<gtk::ToggleButton> = None;
    let mut buttons = Vec::with_capacity(PAGES.len());
    for (name, label) in PAGES {
        let button = gtk::ToggleButton::with_label(label);
        button.add_css_class("gl-segment");
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        match &group {
            Some(group) => button.set_group(Some(group)),
            None => {
                button.set_active(true);
                group = Some(button.clone());
            }
        }
        let stack = stack.clone();
        button.connect_clicked(move |_| {
            stack.set_visible_child_name(name);
        });
        row.append(&button);
        buttons.push((name, button));
    }

    let scroll = gtk::ScrolledWindow::new();
    scroll.add_css_class("gl-settings-switcher-scroll");
    scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    scroll.set_propagate_natural_width(true);
    scroll.set_child(Some(&row));
    scroll.set_valign(gtk::Align::Center);
    (scroll, row, buttons)
}

/// Log the switcher's minimum width against the dialog's width once the
/// dialog is allocated, so the four corners can be compared in a live run.
/// M2t's shape: `settings: switcher min <n> (dialog <w>)`.
fn log_switcher(dialog: &adw::Dialog, switcher: &gtk::Box, scroll: &gtk::ScrolledWindow) {
    let dialog = dialog.clone();
    let switcher = switcher.clone();
    let scroll = scroll.clone();
    let tries = std::cell::Cell::new(0u32);
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        tries.set(tries.get() + 1);
        let width = dialog
            .child()
            .map(|child| child.width())
            .filter(|width| *width > 0)
            .unwrap_or_else(|| dialog.content_width());
        let header = scroll.width();
        if width > 0 && header > 0 {
            let (min, _, _, _) = switcher.measure(gtk::Orientation::Horizontal, -1);
            crate::log!("settings", "switcher min {min} (dialog {width})");
            if min > header {
                crate::log!("settings", "switcher scrolls (min {min} > header {header})");
            } else {
                crate::log!("settings", "switcher fits (min {min} <= header {header})");
            }
            return gtk::glib::ControlFlow::Break;
        }
        if tries.get() >= 100 {
            return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
    });
}

/// Debug-only: run the capture handler for each `command=accelerator` in
/// `GIMBAL_TEXT_TEST_CAPTURES`, one every 400 ms, so a Broadway run can log
/// two captures in a row without injecting keys (CLAUDE.md).
#[cfg(debug_assertions)]
fn debug_captures(editor: &Rc<shortcuts::Editor>) {
    let Ok(spec) = std::env::var("GIMBAL_TEXT_TEST_CAPTURES") else {
        return;
    };
    let specs: Vec<(String, String)> = spec
        .split(',')
        .filter_map(|item| {
            let (command, accelerator) = item.split_once('=')?;
            Some((command.trim().to_string(), accelerator.trim().to_string()))
        })
        .collect();
    if specs.is_empty() {
        return;
    }
    let editor = editor.clone();
    let next = std::cell::Cell::new(0usize);
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(400), move || {
        let index = next.get();
        let Some((command, accelerator)) = specs.get(index) else {
            return gtk::glib::ControlFlow::Break;
        };
        next.set(index + 1);
        shortcuts::test_capture(&editor, command, accelerator);
        gtk::glib::ControlFlow::Continue
    });
}

struct Page {
    scroller: gtk::ScrolledWindow,
    box_: gtk::Box,
}

fn page(scale: f64) -> Page {
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_M, scale));
    let margin = scaled(GAP_L, scale);
    box_.set_margin_top(margin);
    box_.set_margin_bottom(margin);
    box_.set_margin_start(margin);
    box_.set_margin_end(margin);

    let scroller = gtk::ScrolledWindow::new();
    // A page may scroll sideways in a window too narrow for its rows, rather
    // than forcing the whole dialog past the window's edge (M2e r1).
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_width(false);
    scroller.set_child(Some(&box_));
    Page { scroller, box_ }
}

fn section_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.set_xalign(0.0);
    label.set_margin_top(scaled(GAP_S, 1.0));
    label
}

fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .build();
    label.add_css_class("dim-label");
    label
}

fn row(label: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("gl-settings-row");
    let name = gtk::Label::new(Some(label));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.add_css_class("gl-settings-name");
    row.append(&name);
    row.append(control);
    row
}

fn switch_row(
    ui: &Rc<EditorWindow>,
    label: &str,
    get: fn(&gt_core::config::Config) -> bool,
    command: &'static str,
) -> gtk::Box {
    let switch = gtk::Switch::new();
    switch.set_active(get(&ui.state().config()));
    switch.set_valign(gtk::Align::Center);
    switch.set_tooltip_text(Some(label));
    switch.update_property(&[gtk::accessible::Property::Label(label)]);
    {
        let state = ui.state().clone();
        switch.connect_active_notify(move |_| {
            state.dispatch(Caller::Ui, Invocation::new(command));
        });
    }
    row(label, &switch)
}

/// Off or As You Type: whether typing schedules the completion popup.
fn completion_trigger_row(ui: &Rc<EditorWindow>) -> gtk::Box {
    let current = ui.state().config().completion_trigger.clone();
    let segmented = segments(
        ui,
        &[("off", "Off"), ("as-you-type", "As You Type")],
        &current,
        |value| Invocation::new("editor.completion-trigger").arg("trigger", value.to_string()),
    );
    row("Completion", &segmented)
}

/// Word wrap's three-way choice.
fn wrap_row(ui: &Rc<EditorWindow>) -> gtk::Box {
    let current = ui.state().config().word_wrap;
    let value = match current {
        None => "auto",
        Some(true) => "on",
        Some(false) => "off",
    };
    let segmented = segments(
        ui,
        &[("auto", "Automatic"), ("on", "On"), ("off", "Off")],
        value,
        |value| Invocation::new("view.set-word-wrap").arg("value", value.to_string()),
    );
    row("Word Wrap", &segmented)
}

fn final_newline_row(ui: &Rc<EditorWindow>) -> gtk::Box {
    let current = ui.state().config().final_newline;
    let value = match current {
        None => "auto",
        Some(true) => "on",
        Some(false) => "off",
    };
    let segmented = segments(
        ui,
        &[("auto", "Follow File"), ("on", "On"), ("off", "Off")],
        value,
        |value| Invocation::new("view.final-newline").arg("value", value.to_string()),
    );
    row("Final Newline", &segmented)
}

/// The reading-colours segmented row. The scheme dropdown is made insensitive
/// while a reading scheme is on, with M2u's tooltip.
fn reading_segments(ui: &Rc<EditorWindow>, scheme: gtk::DropDown) -> gtk::Box {
    let current = ui.state().reading_colors();
    let segmented = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    segmented.add_css_class("gl-segments");
    let mut group: Option<gtk::ToggleButton> = None;
    for value in READING_COLORS {
        let label = match *value {
            READING_GRAY => "Light on Gray",
            READING_PAPER => "Dark on White",
            READING_THEME => "Theme",
            _ => "Theme",
        };
        let button = gtk::ToggleButton::with_label(label);
        button.add_css_class("gl-segment");
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        button.set_active(current == *value);
        match &group {
            Some(group) => button.set_group(Some(group)),
            None => group = Some(button.clone()),
        }
        let state = ui.state().clone();
        let scheme = scheme.clone();
        let value = *value;
        button.connect_clicked(move |_| {
            state.dispatch(
                Caller::Ui,
                Invocation::new("view.reading-colors").arg("value", value),
            );
            let reading = value != READING_THEME;
            scheme.set_sensitive(!reading);
            scheme.set_tooltip_text(reading.then_some("Reading colours are on"));
        });
        segmented.append(&button);
    }
    row("Reading Colours", &segmented)
}

/// The syntax colour scheme list. M2u: insensitive while reading colours are
/// on.
fn scheme_dropdown(ui: &Rc<EditorWindow>) -> gtk::DropDown {
    let look = &ui.state().look;
    let current = look.color_scheme();
    let mut ids: Vec<String> = vec![gt_core::config::FOLLOW_DESKTOP.to_string()];
    let mut labels: Vec<String> = vec!["Follow desktop".to_string()];
    for (id, name) in look.scheme_ids() {
        labels.push(name);
        ids.push(id);
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = gtk::DropDown::from_strings(&label_refs);
    let selected = ids.iter().position(|id| id == &current).unwrap_or(0) as u32;
    dropdown.set_selected(selected);
    dropdown.set_valign(gtk::Align::Center);
    dropdown.set_hexpand(false);
    let reading_on = look.reading().is_reading();
    dropdown.set_sensitive(!reading_on);
    if reading_on {
        dropdown.set_tooltip_text(Some("Reading colours are on"));
    }
    let ids = Rc::new(ids);
    let state = ui.state().clone();
    dropdown.connect_selected_notify(move |dropdown| {
        let index = dropdown.selected() as usize;
        let Some(scheme) = ids.get(index) else {
            return;
        };
        state.dispatch(
            Caller::Ui,
            Invocation::new("view.color-scheme").arg("scheme", scheme.clone()),
        );
    });
    dropdown
}

/// One font override as a font button plus **Desktop default**.
fn font_row(ui: &Rc<EditorWindow>, editor: bool) -> gtk::Box {
    let config = ui.state().config();
    let current = if editor {
        config.editor_font.clone()
    } else {
        config.font.clone()
    };
    drop(config);

    let label = if editor {
        "Editor Font"
    } else {
        "Interface Font"
    };
    let button = gtk::FontDialogButton::builder()
        .use_font(true)
        .use_size(false)
        .build();
    if let Some(family) = &current {
        button.set_font_desc(&pango::FontDescription::from_string(family));
    }
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(label));
    {
        let state = ui.state().clone();
        let command = if editor {
            "view.editor-font"
        } else {
            "view.interface-font"
        };
        button.connect_font_desc_notify(move |button| {
            let Some(desc) = button.font_desc() else {
                return;
            };
            let Some(family) = desc.family() else {
                return;
            };
            state.dispatch(
                Caller::Ui,
                Invocation::new(command).arg("font", family.to_string()),
            );
        });
    }

    let reset = gtk::Button::with_label("Desktop default");
    reset.add_css_class("flat");
    reset.set_valign(gtk::Align::Center);
    reset.set_tooltip_text(Some("Use the desktop's font"));
    {
        let state = ui.state().clone();
        let command = if editor {
            "view.editor-font-default"
        } else {
            "view.interface-font-default"
        };
        reset.connect_clicked(move |_| {
            state.dispatch(Caller::Ui, Invocation::new(command));
        });
    }

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, scaled(GAP_S, 1.0));
    controls.append(&button);
    controls.append(&reset);
    row(label, &controls)
}

/// The default spell-check language: the provider's default plus every
/// installed dictionary.
fn spell_language_row(ui: &Rc<EditorWindow>) -> gtk::Box {
    let current = ui.state().config().spelling_language.clone();
    let default = crate::spell::default_language();
    let languages = crate::spell::languages();
    let mut codes: Vec<String> = vec![String::new()];
    let mut labels: Vec<String> = vec![match &default {
        Some(default) => format!("Default ({default})"),
        None => "Default".to_string(),
    }];
    for (code, name) in &languages {
        if default.as_deref() == Some(code.as_str()) {
            continue;
        }
        codes.push(code.clone());
        labels.push(name.clone());
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = gtk::DropDown::from_strings(&label_refs);
    let selected = codes.iter().position(|code| *code == current).unwrap_or(0) as u32;
    dropdown.set_selected(selected);
    dropdown.set_valign(gtk::Align::Center);
    if languages.is_empty() {
        dropdown.set_sensitive(false);
        dropdown.set_tooltip_text(Some("No dictionaries found."));
    }
    let codes = Rc::new(codes);
    let state = ui.state().clone();
    dropdown.connect_selected_notify(move |dropdown| {
        let index = dropdown.selected() as usize;
        let Some(code) = codes.get(index) else {
            return;
        };
        if code.is_empty() {
            state.dispatch(Caller::Ui, Invocation::new("spell.default-language-reset"));
        } else {
            state.dispatch(
                Caller::Ui,
                Invocation::new("spell.default-language").arg("language", code.clone()),
            );
        }
    });
    row("Spelling Language", &dropdown)
}

fn lsp_rows(ui: &Rc<EditorWindow>, scale: f64) -> gtk::Box {
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
    let path_env = gt_core::lsp::client::default_path_env();
    let config = ui.state().config();
    for entry in gt_core::lsp::servers::BUILTINS {
        let over = config.lsp.get(entry.language);
        let enabled = over.and_then(|over| over.enabled).unwrap_or(true);
        let command =
            gt_core::lsp::servers::configured_command(entry.language, &config).unwrap_or_default();
        let found = command.first().is_some_and(|program| {
            gt_core::lsp::servers::program_on_path(program, path_env.as_deref())
        });
        let command_text = if command.is_empty() {
            "no command".to_string()
        } else {
            command.join(" ")
        };

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-settings-row");
        let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
        names.set_hexpand(true);
        let name = gtk::Label::new(Some(&format!(
            "{} — {}",
            entry.label,
            if found { "found" } else { "not found on PATH" }
        )));
        name.set_xalign(0.0);
        name.add_css_class("gl-settings-name");
        let command_label = gtk::Label::new(Some(&command_text));
        command_label.set_xalign(0.0);
        command_label.add_css_class("dim-label");
        command_label.set_ellipsize(pango::EllipsizeMode::Middle);
        names.append(&name);
        names.append(&command_label);
        row.append(&names);

        let switch = gtk::Switch::new();
        switch.set_active(enabled);
        switch.set_valign(gtk::Align::Center);
        switch.set_tooltip_text(Some(&format!("Enable {}", entry.label)));
        {
            let state = ui.state().clone();
            let language = entry.language;
            switch.connect_active_notify(move |switch| {
                state.dispatch(
                    Caller::Ui,
                    Invocation::new("lsp.set-enabled")
                        .arg("language", language)
                        .arg("enabled", switch.is_active()),
                );
            });
        }
        row.append(&switch);

        let restart = gtk::Button::with_label("Restart");
        restart.add_css_class("flat");
        restart.set_valign(gtk::Align::Center);
        restart.set_tooltip_text(Some(&format!(
            "Restart {} servers and reset the crash count",
            entry.label
        )));
        {
            let state = ui.state().clone();
            let language = entry.language;
            restart.connect_clicked(move |_| {
                state.dispatch(
                    Caller::Ui,
                    Invocation::new("lsp.restart-language").arg("language", language),
                );
            });
        }
        row.append(&restart);
        box_.append(&row);
    }
    drop(config);
    box_
}

fn title_bar_page(ui: &Rc<EditorWindow>) -> gtk::Box {
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_M, 1.0));
    if !compositor_draws_title_bars() {
        box_.append(&note(
            "This desktop doesn't offer the title-bar protocol, so Gimbal Text always draws \
             its own bar and window buttons.",
        ));
        return box_;
    }
    let current = ui.state().config().title_bar.as_str();
    let segmented = segments(
        ui,
        &[("gimbal", "Gimbal's"), ("desktop", "Desktop's")],
        current,
        |value| Invocation::new("view.title-bar").arg("value", value.to_string()),
    );
    box_.append(&row("Title Bar", &segmented));
    box_.append(&note(
        "Applies to new windows. Open a new window to see the choice.",
    ));
    box_
}

/// A grouped row of toggle buttons that dispatch one command per value.
fn segments(
    ui: &Rc<EditorWindow>,
    values: &[(&'static str, &'static str)],
    current: &str,
    invocation: impl Fn(&'static str) -> Invocation + 'static,
) -> gtk::Box {
    let segmented = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    segmented.add_css_class("gl-segments");
    let mut group: Option<gtk::ToggleButton> = None;
    for (value, label) in values {
        let button = gtk::ToggleButton::with_label(label);
        button.add_css_class("gl-segment");
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        button.set_active(current == *value);
        match &group {
            Some(group) => button.set_group(Some(group)),
            None => group = Some(button.clone()),
        }
        let state = ui.state().clone();
        let value = *value;
        let invocation = invocation(value);
        button.connect_clicked(move |_| {
            state.dispatch(Caller::Ui, invocation.clone());
        });
        segmented.append(&button);
    }
    segmented
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_a_name() {
        assert_eq!(
            page_names(),
            ["appearance", "editor", "files", "window", "shortcuts"]
        );
    }

    #[test]
    fn the_switcher_labels_are_the_briefs() {
        let labels: Vec<&str> = PAGES.iter().map(|(_, label)| *label).collect();
        assert_eq!(
            labels,
            ["Appearance", "Editor", "Files", "Window", "Shortcuts"]
        );
    }
}
