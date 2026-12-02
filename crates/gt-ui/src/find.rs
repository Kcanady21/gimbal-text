// SPDX-License-Identifier: GPL-3.0-or-later
//! The find-and-replace bar: Gimbal Files' `gl-field` look, one per window.
//!
//! The bar only edits search settings and dispatches the registered find
//! commands; the window owns the `GtkSourceSearchContext` and the replacement
//! text.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk::glib;
use gtk::prelude::*;

use crate::window::EditorWindow;
use gt_core::command::{Caller, Invocation};

/// The three search options the bar toggles. They are per window, not per
/// file: switching tabs keeps the current search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchPrefs {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

pub struct FindBar {
    revealer: gtk::Revealer,
    search: gtk::Entry,
    replacement: gtk::Entry,
    replace_row: gtk::Box,
    count: gtk::Label,
    regex: gtk::ToggleButton,
    case: gtk::ToggleButton,
    word: gtk::ToggleButton,
    previous: gtk::Button,
    next: gtk::Button,
    close: gtk::Button,
    replace: gtk::Button,
    replace_all: gtk::Button,
    ui: RefCell<Weak<EditorWindow>>,
}

impl FindBar {
    pub fn new() -> Rc<Self> {
        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        revealer.set_transition_duration(crate::look::motion::ms(120));
        revealer.set_reveal_child(false);

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        outer.add_css_class("gl-search");
        outer.set_spacing(0);

        let search = gtk::Entry::new();
        search.set_placeholder_text(Some("Find"));
        search.set_hexpand(true);
        search.set_width_chars(24);

        let count = gtk::Label::new(None);
        count.set_xalign(0.0);

        let regex = toggle(".*", "Regular expression");
        let case = toggle("Aa", "Match case");
        let word = toggle("ab", "Whole word");
        let previous = icon_button("go-up-symbolic", "Previous match");
        let next = icon_button("go-down-symbolic", "Next match");
        let close = icon_button("window-close-symbolic", "Close Find");

        let field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        field.add_css_class("gl-field");
        field.set_spacing(0);
        field.append(&search);
        field.append(&count);
        field.append(&case);
        field.append(&word);
        field.append(&regex);
        field.append(&previous);
        field.append(&next);
        field.append(&close);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.append(&field);

        let replacement = gtk::Entry::new();
        replacement.set_placeholder_text(Some("Replace with"));
        replacement.set_hexpand(true);
        replacement.set_width_chars(24);
        let replace = gtk::Button::with_label("Replace");
        replace.add_css_class("gl-banner-button");
        let replace_all = gtk::Button::with_label("Replace All");
        replace_all.add_css_class("gl-banner-button");
        let replace_field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        replace_field.add_css_class("gl-field");
        replace_field.set_hexpand(true);
        replace_field.append(&replacement);
        replace_field.append(&replace);
        replace_field.append(&replace_all);
        let replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        replace_row.append(&replace_field);
        replace_row.set_visible(false);

        outer.append(&row);
        outer.append(&replace_row);
        revealer.set_child(Some(&outer));

        let bar = Rc::new(Self {
            revealer,
            search,
            replacement,
            replace_row,
            count,
            regex,
            case,
            word,
            previous,
            next,
            close,
            replace,
            replace_all,
            ui: RefCell::new(Weak::new()),
        });
        bar.wire_buttons();
        bar
    }

    pub fn widget(&self) -> &gtk::Revealer {
        &self.revealer
    }

    pub fn wire(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        let weak = Rc::downgrade(self);
        self.search.connect_changed(move |_| {
            if let Some(bar) = weak.upgrade()
                && let Some(ui) = bar.ui.borrow().upgrade()
            {
                ui.search_text_changed();
            }
        });

        let weak = Rc::downgrade(self);
        let key = gtk::EventControllerKey::new();
        key.connect_key_pressed(move |_, keyval, _, state| {
            let Some(bar) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match keyval {
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    let backward = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
                    bar.dispatch(if backward {
                        "edit.find-previous"
                    } else {
                        "edit.find-next"
                    });
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Escape => {
                    bar.close();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.search.add_controller(key);

        let weak = Rc::downgrade(self);
        self.replacement.connect_activate(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.dispatch("edit.replace-one");
            }
        });
    }

    fn wire_buttons(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.previous.connect_clicked(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.dispatch("edit.find-previous");
            }
        });
        let weak = Rc::downgrade(self);
        self.next.connect_clicked(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.dispatch("edit.find-next");
            }
        });
        let weak = Rc::downgrade(self);
        self.close.connect_clicked(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.close();
            }
        });
        for (button, command) in [
            (self.case.clone(), "edit.find-case"),
            (self.word.clone(), "edit.find-word"),
            (self.regex.clone(), "edit.find-regex"),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(bar) = weak.upgrade() {
                    bar.dispatch(command);
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.replace.connect_clicked(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.dispatch("edit.replace-one");
            }
        });
        let weak = Rc::downgrade(self);
        self.replace_all.connect_clicked(move |_| {
            if let Some(bar) = weak.upgrade() {
                bar.dispatch("edit.replace-all");
            }
        });
    }

    /// Show the bar, optionally with the replace row. A selection is copied
    /// into an empty search field, as GNOME's find bars do.
    pub fn open(self: &Rc<Self>, ui: &Rc<EditorWindow>, replace: bool) {
        if self.search.text().is_empty()
            && let Some(text) = ui.selection_text()
        {
            self.search.set_text(&text);
        }
        self.replace_row.set_visible(replace);
        self.revealer.set_reveal_child(true);
        self.search.grab_focus();
        self.search.select_region(0, -1);
        ui.search_opened();
    }

    pub fn close(self: &Rc<Self>) {
        self.revealer.set_reveal_child(false);
        self.count.set_text("");
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.search_closed();
        }
    }

    pub fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    pub fn search_text(&self) -> String {
        self.search.text().to_string()
    }

    pub fn replacement(&self) -> String {
        self.replacement.text().to_string()
    }

    /// Tests: type into the search entry (its `changed` handler updates the
    /// search context, as typing does).
    #[cfg(test)]
    pub fn set_search_text_for_test(&self, text: &str) {
        self.search.set_text(text);
    }

    #[cfg(test)]
    pub fn set_replacement_for_test(&self, text: &str) {
        self.replacement.set_text(text);
    }

    pub fn apply_prefs(&self, prefs: SearchPrefs) {
        self.regex.set_active(prefs.regex);
        self.case.set_active(prefs.case_sensitive);
        self.word.set_active(prefs.whole_word);
    }

    pub fn set_count(&self, text: &str, error: bool) {
        self.count.set_text(text);
        if error {
            self.count.add_css_class("gl-search-error");
        } else {
            self.count.remove_css_class("gl-search-error");
        }
    }

    fn dispatch(self: &Rc<Self>, command: &str) {
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.state().dispatch(Caller::Ui, Invocation::new(command));
        }
    }
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("gl-icon-button");
    button.set_child(Some(&gtk::Image::from_icon_name(icon)));
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
}

fn toggle(label: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::with_label(label);
    button.add_css_class("gl-field-toggle");
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
}
