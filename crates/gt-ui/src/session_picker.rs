// SPDX-License-Identifier: GPL-3.0-or-later
//! The session picker: a `gl-` dialog listing named sessions.

use std::rc::Rc;
use std::time::SystemTime;

use adw::prelude::*;
use gtk::gio;

use crate::app::State;
use crate::look::tokens::{GAP_L, GAP_M, GAP_S, scaled};
use crate::window::EditorWindow;
use gt_core::command::{Caller, Invocation};
use gt_core::session;

/// Open the picker for the active window.
pub fn manage(state: &Rc<State>, parent: &Rc<EditorWindow>) {
    let scale = state.scale();
    let dialog = adw::Dialog::new();
    dialog.set_title("Sessions");
    dialog.set_content_width(scaled(560.0, scale));
    dialog.set_content_height(scaled(440.0, scale));
    dialog.add_css_class("gl-session-dialog");

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("gl-session-dialog");
    root.set_margin_top(scaled(GAP_L, scale));
    root.set_margin_bottom(scaled(GAP_M, scale));
    root.set_margin_start(scaled(GAP_L, scale));
    root.set_margin_end(scaled(GAP_L, scale));
    root.set_spacing(scaled(GAP_M, scale));

    let heading = gtk::Label::new(None);
    heading.set_markup(&format!(
        "<b>Sessions</b>\n<span size=\"small\">Current: {}</span>",
        glib_escape(&state.session_name())
    ));
    heading.set_xalign(0.0);
    heading.set_use_markup(true);
    root.append(&heading);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_vexpand(true);
    scroller.set_hexpand(true);
    let list = gtk::ListBox::new();
    list.add_css_class("gl-session-list");
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.set_activate_on_single_click(false);
    list.set_show_separators(false);
    scroller.set_child(Some(&list));
    root.append(&scroller);

    let sessions = state.sessions();
    let current = state.session_name();
    let names: Rc<Vec<String>> = Rc::new(sessions.iter().map(|info| info.name.clone()).collect());
    if sessions.is_empty() {
        let empty = gtk::Label::new(Some("No saved sessions yet."));
        empty.add_css_class("gl-session-meta");
        empty.set_xalign(0.0);
        empty.set_margin_top(scaled(GAP_M, scale));
        empty.set_margin_start(scaled(GAP_S, scale));
        list.append(&empty);
    }
    let now = SystemTime::now();
    let mut selected: Option<gtk::ListBoxRow> = None;
    for info in &sessions {
        let row = gtk::ListBoxRow::new();
        row.add_css_class("gl-session-row");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.set_spacing(scaled(GAP_M, scale));
        line.set_margin_top(scaled(GAP_S, scale));
        line.set_margin_bottom(scaled(GAP_S, scale));
        line.set_margin_start(scaled(GAP_M, scale));
        line.set_margin_end(scaled(GAP_M, scale));

        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.set_spacing(scaled(2.0, scale));
        let name = gtk::Label::new(Some(&info.name));
        name.add_css_class("gl-session-name");
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.append(&name);
        let files = match info.files {
            1 => "1 file".to_string(),
            count => format!("{count} files"),
        };
        let meta = gtk::Label::new(Some(&format!(
            "{files} · {}",
            session::ago(info.modified, now)
        )));
        meta.add_css_class("gl-session-meta");
        meta.set_xalign(0.0);
        text.append(&meta);
        line.append(&text);

        if info.name == current {
            let mark = gtk::Label::new(Some("Current"));
            mark.add_css_class("gl-session-current");
            line.append(&mark);
        }
        row.set_child(Some(&line));
        list.append(&row);
        if info.name == current || selected.is_none() {
            selected = Some(row);
        }
    }
    if let Some(row) = &selected {
        list.select_row(Some(row));
    }

    let selected_name = {
        let list = list.clone();
        let names = names.clone();
        move || -> Option<String> {
            let row = list.selected_row()?;
            names.get(row.index().max(0) as usize).cloned()
        }
    };
    // What is inside the dialog holds it weakly, or it would never go.
    let dialog_for_enter = dialog.downgrade();
    let state_for_enter = state.clone();
    list.connect_row_activated(move |_, row| {
        let Some(name) = names.get(row.index().max(0) as usize).cloned() else {
            return;
        };
        if let Some(dialog) = dialog_for_enter.upgrade() {
            dialog.close();
        }
        state_for_enter.dispatch(
            Caller::Ui,
            Invocation::new("session.open").arg("name", name),
        );
    });

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    buttons.add_css_class("gl-session-buttons");
    buttons.set_spacing(scaled(GAP_S, scale));
    let open = dialog_button("Open", true);
    let rename = dialog_button("Rename…", false);
    let delete = dialog_button("Delete…", false);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let new = dialog_button("New Session…", false);
    buttons.append(&open);
    buttons.append(&rename);
    buttons.append(&delete);
    buttons.append(&spacer);
    buttons.append(&new);
    root.append(&buttons);

    {
        let selected_name = selected_name.clone();
        let state = state.clone();
        let dialog = dialog.downgrade();
        open.connect_clicked(move |_| {
            let Some(name) = selected_name() else {
                return;
            };
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
            state.dispatch(
                Caller::Ui,
                Invocation::new("session.open").arg("name", name),
            );
        });
    }
    {
        let selected_name = selected_name.clone();
        let state = state.clone();
        let dialog = dialog.downgrade();
        rename.connect_clicked(move |_| {
            let (Some(old), Some(dialog)) = (selected_name(), dialog.upgrade()) else {
                return;
            };
            let initial = old.clone();
            prompt(&dialog, "Rename Session", "Choose a new name.", &initial, {
                let state = state.clone();
                move |name| {
                    state.dispatch(
                        Caller::Ui,
                        Invocation::new("session.rename")
                            .arg("name", name)
                            .arg("from", old.clone()),
                    );
                }
            });
        });
    }
    {
        let selected_name = selected_name.clone();
        let state = state.clone();
        let dialog = dialog.downgrade();
        delete.connect_clicked(move |_| {
            let Some(name) = selected_name() else {
                return;
            };
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
            state.dispatch(
                Caller::Ui,
                Invocation::new("session.delete").arg("name", name),
            );
        });
    }
    {
        let state = state.clone();
        let dialog = dialog.downgrade();
        new.connect_clicked(move |_| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            prompt(
                &dialog,
                "New Session",
                "Copy the working session to a new name.",
                "Session",
                {
                    let state = state.clone();
                    move |name| {
                        state.dispatch(
                            Caller::Ui,
                            Invocation::new("session.save-as").arg("name", name),
                        );
                    }
                },
            );
        });
    }

    dialog.set_child(Some(&root));
    dialog.present(Some(parent.gtk_window()));
    crate::log!(
        "session",
        "opened the picker ({} session(s))",
        sessions.len()
    );
}

fn dialog_button(label: &str, suggested: bool) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("gl-session-button");
    if suggested {
        button.add_css_class("suggested");
    }
    button
}

/// The ☰ menu's **Save Session As…**.
pub fn prompt_save_as(state: &Rc<State>, parent: &Rc<EditorWindow>) {
    let state = state.clone();
    prompt(
        parent.gtk_window(),
        "Save Session As",
        "Copy the working session to a new name.",
        "Session",
        move |name| {
            state.dispatch(
                Caller::Ui,
                Invocation::new("session.save-as").arg("name", name),
            );
        },
    );
}

fn prompt(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    body: &str,
    initial: &str,
    run: impl Fn(String) + 'static,
) {
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    dialog.add_responses(&[("cancel", "Cancel"), ("ok", "OK")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    dialog.set_extra_child(Some(&entry));
    dialog.choose(Some(parent), None::<&gio::Cancellable>, move |response| {
        if response.as_str() != "ok" {
            return;
        }
        let name = entry.text().trim().to_string();
        if session::valid_name(&name) {
            run(name);
        }
    });
}

fn glib_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
