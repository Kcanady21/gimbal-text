// SPDX-License-Identifier: GPL-3.0-or-later
//! One editor window: the custom header over a stack of tab editors, with
//! the Vim command bar at the bottom when Vim mode is on.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::pango;
use sourceview5::prelude::*;

use crate::app::State;
use crate::header::Header;
use crate::look::blur::Blur;
use crate::look::tokens::{DEFAULT_H, DEFAULT_W, scaled};
use gt_core::config::Config;
use gt_core::document;

/// What the header needs to draw one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabView {
    pub title: String,
    pub active: bool,
    pub modified: bool,
}

struct Vim {
    context: sourceview5::VimIMContext,
    controller: gtk::EventControllerKey,
}

struct Tab {
    name: String,
    buffer: sourceview5::Buffer,
    view: sourceview5::View,
    scroller: gtk::ScrolledWindow,
    stack_name: String,
    language: Option<sourceview5::Language>,
    vim: RefCell<Option<Vim>>,
}

impl Tab {
    fn apply_options(&self, config: &Config) {
        let language_id = self
            .language
            .as_ref()
            .map(|language| language.id().to_string());
        let wrap = config
            .word_wrap
            .unwrap_or_else(|| document::word_wrap_for_language(language_id.as_deref()));
        self.view.set_wrap_mode(if wrap {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        self.view.set_show_line_numbers(config.line_numbers);
        self.view
            .set_highlight_current_line(config.highlight_current_line);
        self.buffer
            .set_highlight_matching_brackets(config.highlight_matching_brackets);
        self.view.set_auto_indent(config.auto_indent);
        self.view
            .space_drawer()
            .set_enable_matrix(config.show_whitespace);
        self.view.set_tab_width(config.tab_width);
        self.view.set_indent_width(config.tab_width as i32);
        self.view
            .set_insert_spaces_instead_of_tabs(config.insert_spaces);
    }

    fn is_modified(&self) -> bool {
        self.buffer.is_modified()
    }
}

pub struct EditorWindow {
    window: adw::ApplicationWindow,
    state: Rc<State>,
    header: Rc<Header>,
    stack: gtk::Stack,
    tabs: RefCell<Vec<Rc<Tab>>>,
    active: Cell<usize>,
    next_untitled: Cell<u32>,
    vim_bar: gtk::Box,
    vim_command: gtk::Label,
    vim_command_bar: gtk::Label,
    blur: RefCell<Blur>,
}

impl EditorWindow {
    pub fn new(state: &Rc<State>, application: &adw::Application) -> Rc<Self> {
        let scale = state.scale();
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title(gt_core::APP_NAME)
            .build();
        window.set_default_size(
            scaled(f64::from(DEFAULT_W), scale),
            scaled(f64::from(DEFAULT_H), scale),
        );
        window.add_css_class("gimbal-look");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.set_content(Some(&root));

        let header = Header::new();
        root.append(header.widget());

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(crate::look::motion::ms(120));
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("gl-body");
        body.set_vexpand(true);
        body.append(&stack);
        root.append(&body);

        let vim_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        vim_bar.add_css_class("gl-status");
        vim_bar.set_visible(false);
        let vim_command = gtk::Label::new(None);
        vim_command.add_css_class("gl-mono");
        vim_command.set_ellipsize(pango::EllipsizeMode::End);
        vim_command.set_xalign(0.0);
        vim_command.set_hexpand(true);
        let vim_command_bar = gtk::Label::new(None);
        vim_command_bar.add_css_class("gl-status-bar");
        vim_command_bar.add_css_class("gl-mono");
        vim_command_bar.set_ellipsize(pango::EllipsizeMode::End);
        vim_command_bar.set_max_width_chars(40);
        vim_command_bar.set_xalign(1.0);
        vim_bar.append(&vim_command);
        vim_bar.append(&vim_command_bar);
        root.append(&vim_bar);

        let blur = Blur::attach(
            window.upcast_ref::<gtk::Window>(),
            scale,
            state.look.opacity(),
        );

        let ui = Rc::new(Self {
            window,
            state: state.clone(),
            header: header.clone(),
            stack,
            tabs: RefCell::new(Vec::new()),
            active: Cell::new(0),
            next_untitled: Cell::new(0),
            vim_bar,
            vim_command,
            vim_command_bar,
            blur: RefCell::new(blur),
        });
        header.wire(&ui);
        ui.new_tab();
        crate::log!("window", "opened a window at scale {scale:.2}");
        ui
    }

    pub fn gtk_window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn state(&self) -> &Rc<State> {
        &self.state
    }

    pub fn present(&self) {
        self.window.present();
    }

    /// The scale changed: the stylesheet is regenerated once by `Look`; the
    /// blur's corner radius is the per-window part.
    pub fn set_scale(&self, scale: f64) {
        self.blur.borrow().set_scale(scale);
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.borrow().len()
    }

    pub fn active_index(&self) -> usize {
        self.active.get()
    }

    pub fn tab_views(&self) -> Vec<TabView> {
        let active = self.active.get();
        self.tabs
            .borrow()
            .iter()
            .enumerate()
            .map(|(index, tab)| TabView {
                title: tab.name.clone(),
                active: index == active,
                modified: tab.is_modified(),
            })
            .collect()
    }

    fn current_tab(&self) -> Option<Rc<Tab>> {
        let active = self.active.get();
        self.tabs.borrow().get(active).cloned()
    }

    /// Open a new untitled document and make it active. File opening arrives
    /// with M1c; the view, language picker and options are ready for it.
    pub fn new_tab(self: &Rc<Self>) {
        let number = self.next_untitled.get() + 1;
        self.next_untitled.set(number);
        let name = document::untitled_name(number);

        let buffer = sourceview5::Buffer::new(None);
        let language = language_for(None, None);
        if let Some(language) = &language {
            buffer.set_language(Some(language));
        }
        buffer.set_highlight_syntax(true);
        let view = sourceview5::View::with_buffer(&buffer);
        view.add_css_class("gl-editor");
        view.set_hexpand(true);
        view.set_vexpand(true);

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-editor-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&view));

        let stack_name = format!("tab-{number}");
        self.stack.add_named(&scroller, Some(&stack_name));

        let tab = Rc::new(Tab {
            name,
            buffer,
            view,
            scroller,
            stack_name,
            language,
            vim: RefCell::new(None),
        });
        {
            let config = self.state.config();
            tab.apply_options(&config);
        }
        tab.buffer
            .set_style_scheme(self.state.look.style_scheme().as_ref());

        let weak = Rc::downgrade(self);
        tab.buffer.connect_modified_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.tab_changed();
            }
        });

        self.tabs.borrow_mut().push(tab.clone());
        let index = self.tabs.borrow().len() - 1;
        self.set_active(index);
        self.header.refresh(self);
        if self.state.config().vim_mode {
            self.enable_vim(&tab);
            self.sync_vim();
        }
        tab.view.grab_focus();
        crate::log!(
            "tab",
            "opened {} ({} tabs)",
            tab.name,
            self.tabs.borrow().len()
        );
    }

    pub fn activate_tab(self: &Rc<Self>, index: usize) {
        self.set_active(index);
        self.header.refresh(self);
        if let Some(tab) = self.current_tab() {
            tab.view.grab_focus();
        }
    }

    pub fn close_tab(self: &Rc<Self>, index: usize) {
        let len = self.tabs.borrow().len();
        if index >= len {
            return;
        }
        if len == 1 {
            self.window.close();
            return;
        }
        let tab = self.tabs.borrow_mut().remove(index);
        self.stack.remove(&tab.scroller);
        let active = self.active.get();
        let next = if index < active {
            active - 1
        } else if index == active {
            index.saturating_sub(1)
        } else {
            active
        };
        self.set_active(next.min(len - 2));
        self.header.refresh(self);
        crate::log!(
            "tab",
            "closed {} ({} tabs)",
            tab.name,
            self.tabs.borrow().len()
        );
    }

    pub fn move_tab(self: &Rc<Self>, from: usize, to: usize) {
        let mut tabs = self.tabs.borrow_mut();
        if from >= tabs.len() || to >= tabs.len() {
            return;
        }
        let active = self.active.get();
        let tab = tabs.remove(from);
        tabs.insert(to, tab);
        drop(tabs);
        let next = if active == from {
            to
        } else if from < active && active <= to {
            active - 1
        } else if to <= active && active < from {
            active + 1
        } else {
            active
        };
        self.set_active(next);
        self.header.refresh(self);
    }

    pub fn next_tab(self: &Rc<Self>, forward: bool) {
        let len = self.tabs.borrow().len();
        if len == 0 {
            return;
        }
        let active = self.active.get();
        let next = if forward {
            (active + 1) % len
        } else {
            (active + len - 1) % len
        };
        self.activate_tab(next);
    }

    /// Reapply every editor option to every open view.
    pub fn apply_editor_options(&self) {
        let config = self.state.config();
        for tab in self.tabs.borrow().iter() {
            tab.apply_options(&config);
        }
    }

    /// Give every buffer the look's current syntax scheme.
    pub fn apply_style_scheme(&self) {
        let scheme = self.state.look.style_scheme();
        for tab in self.tabs.borrow().iter() {
            tab.buffer.set_style_scheme(scheme.as_ref());
        }
    }

    /// Turn Vim mode on or off for every tab. The command bar appears only
    /// while it is on.
    pub fn set_vim_mode(self: &Rc<Self>, on: bool) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in &tabs {
            if on {
                self.enable_vim(tab);
            } else {
                self.disable_vim(tab);
            }
        }
        self.sync_vim();
    }

    pub fn open_goto_line(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let popover = gtk::Popover::new();
        popover.set_parent(&tab.view);
        popover.set_has_arrow(true);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Line number"));
        entry.set_input_purpose(gtk::InputPurpose::Digits);
        let buffer = tab.buffer.clone();
        let popover_closed = popover.clone();
        entry.connect_activate(move |entry| {
            if let Ok(line) = entry.text().trim().parse::<i32>() {
                let line = line.clamp(1, buffer.line_count()) - 1;
                if let Some(iter) = buffer.iter_at_line(line) {
                    buffer.place_cursor(&iter);
                }
            }
            popover_closed.popdown();
        });
        popover.set_child(Some(&entry));
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
        entry.grab_focus();
    }

    fn set_active(&self, index: usize) {
        let stack_name = {
            let tabs = self.tabs.borrow();
            let Some(tab) = tabs.get(index) else {
                return;
            };
            tab.stack_name.clone()
        };
        self.active.set(index);
        self.stack.set_visible_child_name(&stack_name);
        self.update_title();
        self.sync_vim();
    }

    fn update_title(&self) {
        let title = match self.current_tab() {
            Some(tab) if tab.is_modified() => format!("• {} — {}", tab.name, gt_core::APP_NAME),
            Some(tab) => format!("{} — {}", tab.name, gt_core::APP_NAME),
            None => gt_core::APP_NAME.to_string(),
        };
        self.window.set_title(Some(&title));
    }

    fn tab_changed(self: &Rc<Self>) {
        self.header.refresh(self);
        self.update_title();
    }

    fn enable_vim(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.vim.borrow().is_some() {
            return;
        }
        let context = sourceview5::VimIMContext::new();
        let controller = gtk::EventControllerKey::new();
        controller.set_im_context(Some(&context));
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        tab.view.add_controller(controller.clone());
        context.set_client_widget(Some(&tab.view));

        let weak_ui = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let ui = weak_ui.clone();
        let tab_weak = weak_tab.clone();
        context.connect_command_text_notify(move |context| {
            if let (Some(ui), Some(tab)) = (ui.upgrade(), tab_weak.upgrade()) {
                ui.vim_changed(&tab, context);
            }
        });
        let ui = weak_ui;
        let tab_weak = weak_tab;
        context.connect_command_bar_text_notify(move |context| {
            if let (Some(ui), Some(tab)) = (ui.upgrade(), tab_weak.upgrade()) {
                ui.vim_changed(&tab, context);
            }
        });

        *tab.vim.borrow_mut() = Some(Vim {
            context,
            controller,
        });
    }

    fn disable_vim(&self, tab: &Tab) {
        if let Some(vim) = tab.vim.borrow_mut().take() {
            tab.view.remove_controller(&vim.controller);
        }
    }

    fn vim_changed(self: &Rc<Self>, tab: &Rc<Tab>, context: &sourceview5::VimIMContext) {
        if self
            .current_tab()
            .is_some_and(|current| Rc::ptr_eq(&current, tab))
        {
            self.vim_command.set_text(&context.command_text());
            self.vim_command_bar.set_text(&context.command_bar_text());
        }
    }

    fn sync_vim(&self) {
        let on = self.state.config().vim_mode;
        self.vim_bar.set_visible(on);
        if !on {
            self.vim_command.set_text("");
            self.vim_command_bar.set_text("");
            return;
        }
        let Some(tab) = self.current_tab() else {
            self.vim_command.set_text("");
            self.vim_command_bar.set_text("");
            return;
        };
        let vim = tab.vim.borrow();
        match vim.as_ref() {
            Some(vim) => {
                self.vim_command.set_text(&vim.context.command_text());
                self.vim_command_bar
                    .set_text(&vim.context.command_bar_text());
            }
            None => {
                self.vim_command.set_text("");
                self.vim_command_bar.set_text("");
            }
        }
    }
}

/// GtkSourceView's language for a file name and content type. M1b's new tabs
/// are untitled (no language); M1c passes the opened file's path and type.
fn language_for(
    path: Option<&std::path::Path>,
    content_type: Option<&str>,
) -> Option<sourceview5::Language> {
    let filename = path
        .and_then(|path| path.to_str())
        .filter(|name| !name.is_empty());
    let content_type = content_type.filter(|kind| !kind.is_empty());
    // GtkSourceView asserts when both are NULL; an untitled tab has neither.
    if filename.is_none() && content_type.is_none() {
        return None;
    }
    sourceview5::LanguageManager::default().guess_language(filename, content_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untitled_tab_never_queries_the_language_manager() {
        // GtkSourceView asserts when both the file name and content type are
        // NULL, so the guard must answer before the manager is touched.
        assert!(language_for(None, None).is_none());
        assert!(language_for(Some(std::path::Path::new("")), Some("")).is_none());
    }
}
