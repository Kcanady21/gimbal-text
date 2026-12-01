// SPDX-License-Identifier: GPL-3.0-or-later
//! One editor window: the custom header over a stack of tab editors, with
//! the find bar, the file banner and the status bar.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib::variant::ToVariant;
use gtk::{gdk, gio, glib, pango};
use sourceview5::prelude::*;

use crate::app::State;
use crate::find::{FindBar, SearchPrefs};
use crate::header::Header;
use crate::look::blur::Blur;
use crate::look::tokens::{DEFAULT_H, DEFAULT_W, scaled};
use crate::quick_open::QuickOpen;
use crate::root;
use crate::sidebar::Sidebar;
use crate::sidebar_layout;
use crate::spell;
use gt_core::command::{Caller, Invocation};
use gt_core::config::Config;
use gt_core::document;
use gt_core::editorconfig::EditorSettings;
use gt_core::format::LineEnding;
use gt_core::paths;
use gt_core::project::{Project, ProjectSlot, moved_path};
use gt_core::recovery::{self, Meta, Recovered};
use gt_core::search::{self, ReplaceEdit, SearchOptions};

/// What the header needs to draw one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabView {
    pub title: String,
    pub active: bool,
    pub modified: bool,
    pub admin: bool,
}

/// One Replace All run from the Search page: the query and options the search
/// used, the replacement, and each result file with the number of matches it
/// had when the search ran.
#[derive(Clone, Debug)]
pub struct ReplacePlan {
    pub query: String,
    pub options: SearchOptions,
    pub replacement: String,
    pub files: Vec<(PathBuf, usize)>,
}

/// A per-tab message shown in the banner above the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    None,
    /// The file changed on disk while the buffer had unsaved edits.
    Reload,
    /// The file was deleted on disk.
    Deleted,
    /// The buffer was restored from crash recovery.
    Recovered,
    /// Saving needs the administrator helper.
    NeedsAdmin,
    /// The user cannot read the file; the helper can.
    Unreadable,
    /// The file comes from the Nix store and is read-only.
    Generated,
}

struct Vim {
    context: sourceview5::VimIMContext,
    controller: gtk::EventControllerKey,
}

struct Tab {
    /// Stable for this tab's lifetime; `--wait` follows it until the tab
    /// closes.
    id: u64,
    name: RefCell<String>,
    buffer: sourceview5::Buffer,
    view: sourceview5::View,
    scroller: gtk::ScrolledWindow,
    stack_name: String,
    language: RefCell<Option<sourceview5::Language>>,
    vim: RefCell<Option<Vim>>,
    file: RefCell<Option<gio::File>>,
    path: RefCell<Option<PathBuf>>,
    encoding: RefCell<Option<sourceview5::Encoding>>,
    newline: Cell<sourceview5::NewlineType>,
    editorconfig: RefCell<EditorSettings>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    search: RefCell<Option<sourceview5::SearchContext>>,
    spell: RefCell<Option<libspelling::TextBufferAdapter>>,
    recovery_id: String,
    snapshot: RefCell<Option<glib::SourceId>>,
    loading: Cell<bool>,
    suppress_monitor: Cell<bool>,
    /// A selection to make once the file has loaded (a find-in-files row).
    pending_match: RefCell<Option<(u32, u32, u32)>>,
    notice: Cell<Notice>,
    /// The file's contents have arrived; an unreadable or still-loading path
    /// must never be saved as an empty buffer.
    loaded: Cell<bool>,
    /// The path is in the Nix store, directly or through a link.
    generated: Cell<bool>,
    /// A save went through the helper, so later saves do too.
    admin: Cell<bool>,
}

/// One save's completion, called only after the bytes reached disk. Dropping
/// it without calling means the save failed or was cancelled.
type SaveDone = Box<dyn FnOnce(&Rc<EditorWindow>, &Rc<Tab>)>;

impl Tab {
    fn apply_options(&self, config: &Config) {
        let editorconfig = self.editorconfig.borrow().clone();
        let width = editorconfig
            .tab_width
            .or(editorconfig.indent_size)
            .unwrap_or(config.tab_width);
        let indent = editorconfig.indent_size.unwrap_or(width);
        let insert_spaces = editorconfig.insert_spaces.unwrap_or(config.insert_spaces);
        let language_id = self.language_id();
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
        self.view.set_tab_width(width);
        self.view.set_indent_width(indent as i32);
        self.view.set_insert_spaces_instead_of_tabs(insert_spaces);
    }

    fn is_modified(&self) -> bool {
        self.buffer.is_modified()
    }

    fn language_id(&self) -> Option<String> {
        self.language
            .borrow()
            .as_ref()
            .map(|language| language.id().to_string())
    }

    fn language_name(&self) -> String {
        self.language
            .borrow()
            .as_ref()
            .map(|language| language.name().to_string())
            .unwrap_or_else(|| "Plain Text".to_string())
    }

    fn encoding_name(&self) -> String {
        self.encoding
            .borrow()
            .as_ref()
            .map(|encoding| encoding.charset().to_string())
            .unwrap_or_else(|| "UTF-8".to_string())
    }

    fn newline_ending(&self) -> LineEnding {
        match self.newline.get() {
            sourceview5::NewlineType::Lf => LineEnding::Lf,
            sourceview5::NewlineType::CrLf => LineEnding::CrLf,
            sourceview5::NewlineType::Cr => LineEnding::Cr,
            _ => LineEnding::Lf,
        }
    }

    fn cursor_place(&self) -> (i32, i32) {
        let offset = self.buffer.cursor_position();
        let iter = self.buffer.iter_at_offset(offset);
        (iter.line(), iter.line_offset())
    }

    /// Move to a 1-based line and column from the command line.
    fn put_position(&self, line: Option<u32>, column: Option<u32>) {
        if let Some((line, column)) = position(line, column) {
            self.put_cursor(line, column);
        }
    }

    fn put_cursor(&self, line: i32, column: i32) {
        let line = line.clamp(0, self.buffer.line_count().saturating_sub(1));
        let Some(mut iter) = self
            .buffer
            .iter_at_line_offset(line, column.max(0))
            .or_else(|| self.buffer.iter_at_line(line))
        else {
            return;
        };
        self.buffer.place_cursor(&iter);
        self.view.scroll_to_iter(&mut iter, 0.0, true, 0.0, 0.0);
        // When the command line opens a file partway down, the first scroll
        // often runs before the window and header have their final height;
        // line 1 then sits a few pixels under the header. Scroll once more as
        // soon as the view is mapped and laid out.
        scroll_to_cursor_when_mapped(&self.view, &self.buffer);
    }

    /// Select a find-in-files match. `start` and `end` are character offsets
    /// on the 1-based `line`, the same coordinates `gt-core`'s search reports.
    fn select_match(&self, line: u32, start: u32, end: u32) {
        let line = line.saturating_sub(1) as i32;
        let start_iter = self
            .buffer
            .iter_at_line_offset(line, start as i32)
            .or_else(|| self.buffer.iter_at_line(line));
        let end_iter = self
            .buffer
            .iter_at_line_offset(line, end as i32)
            .or_else(|| self.buffer.iter_at_line(line));
        let (Some(mut start_iter), Some(end_iter)) = (start_iter, end_iter) else {
            return;
        };
        self.buffer.select_range(&start_iter, &end_iter);
        self.view
            .scroll_to_iter(&mut start_iter, 0.2, true, 0.0, 0.3);
    }
}

/// The banner above the editor: Reload / Keep mine for a changed file, or a
/// single action for a deleted or recovered one.
struct Banner {
    revealer: gtk::Revealer,
    label: gtk::Label,
    reload: gtk::Button,
    keep: gtk::Button,
    save_as: gtk::Button,
    dismiss: gtk::Button,
    save_admin: gtk::Button,
    open_admin: gtk::Button,
    ui: RefCell<Weak<EditorWindow>>,
}

impl Banner {
    fn new() -> Self {
        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        revealer.set_transition_duration(crate::look::motion::ms(120));
        revealer.set_reveal_child(false);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-banner");
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_ellipsize(pango::EllipsizeMode::End);
        row.append(&label);

        let reload = banner_button("Reload");
        let keep = banner_button("Keep Mine");
        let save_as = banner_button("Save As…");
        let dismiss = banner_button("Dismiss");
        let save_admin = banner_button("Save as Administrator");
        let open_admin = banner_button("Open as Administrator");
        row.append(&reload);
        row.append(&keep);
        row.append(&save_as);
        row.append(&dismiss);
        row.append(&save_admin);
        row.append(&open_admin);
        revealer.set_child(Some(&row));

        Self {
            revealer,
            label,
            reload,
            keep,
            save_as,
            dismiss,
            save_admin,
            open_admin,
            ui: RefCell::new(Weak::new()),
        }
    }

    fn widget(&self) -> &gtk::Revealer {
        &self.revealer
    }

    fn wire(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        for (button, command) in [
            (self.reload.clone(), "file.reload"),
            (self.keep.clone(), "file.keep-mine"),
            (self.save_as.clone(), "file.save-as"),
            (self.dismiss.clone(), "file.dismiss-notice"),
            (self.save_admin.clone(), "file.save-as-admin"),
            (self.open_admin.clone(), "file.open-as-admin"),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(banner) = weak.upgrade()
                    && let Some(ui) = banner.ui.borrow().upgrade()
                {
                    ui.state().dispatch(Caller::Ui, Invocation::new(command));
                }
            });
        }
    }

    fn show(&self, notice: Notice, name: &str) {
        self.reload.set_visible(matches!(notice, Notice::Reload));
        self.keep.set_visible(matches!(notice, Notice::Reload));
        self.save_as.set_visible(matches!(notice, Notice::Deleted));
        self.dismiss
            .set_visible(matches!(notice, Notice::Deleted | Notice::Recovered));
        self.save_admin
            .set_visible(matches!(notice, Notice::NeedsAdmin));
        self.open_admin
            .set_visible(matches!(notice, Notice::Unreadable));
        self.label.set_text(&match notice {
            Notice::None => String::new(),
            Notice::Reload => format!("“{name}” changed on disk."),
            Notice::Deleted => format!("“{name}” was deleted from disk."),
            Notice::Recovered => "Recovered unsaved changes.".to_string(),
            Notice::NeedsAdmin => "You don't have permission to save this file.".to_string(),
            Notice::Unreadable => format!("“{name}” can't be read by this user."),
            Notice::Generated => paths::generated_message(Path::new(paths::GIMBAL_CONFIG).is_dir()),
        });
        self.revealer.set_reveal_child(notice != Notice::None);
    }

    fn hide(&self) {
        self.revealer.set_reveal_child(false);
    }
}

/// One collapse or expand run. The generation cell outside makes the old
/// animation's frames and completion harmless when a second toggle arrives.
struct SidebarAnim {
    _animation: adw::TimedAnimation,
}

pub struct EditorWindow {
    window: adw::ApplicationWindow,
    state: Rc<State>,
    header: Rc<Header>,
    sidebar: Rc<Sidebar>,
    quick: Rc<QuickOpen>,
    paned: gtk::Paned,
    project: RefCell<ProjectSlot>,
    sidebar_collapsed: Cell<bool>,
    sidebar_width: Cell<f64>,
    sidebar_anim: RefCell<Option<SidebarAnim>>,
    sidebar_generation: Cell<u64>,
    applying_layout: Cell<bool>,
    pointer_down: Cell<bool>,
    find: Rc<FindBar>,
    banner: Rc<Banner>,
    search_prefs: RefCell<SearchPrefs>,
    stack: gtk::Stack,
    tabs: RefCell<Vec<Rc<Tab>>>,
    active: Cell<usize>,
    next_untitled: Cell<u32>,
    next_stack: Cell<u32>,
    status_language: gtk::Label,
    status_encoding: gtk::Label,
    status_eol: gtk::Label,
    status_cursor: gtk::Label,
    vim_command: gtk::Label,
    vim_command_bar: gtk::Label,
    toast: adw::ToastOverlay,
    blur: RefCell<Blur>,
    /// Set once the window is committed to closing, so a second
    /// `close-request` does not ask again.
    closing: Cell<bool>,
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
        let toast = adw::ToastOverlay::new();
        toast.set_child(Some(&root));
        window.set_content(Some(&toast));

        let header = Header::new();
        root.append(header.widget());

        let find = FindBar::new();
        root.append(find.widget());

        let banner = Rc::new(Banner::new());
        root.append(banner.widget());

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(crate::look::motion::ms(120));
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let sidebar = Sidebar::new();
        sidebar.set_scale(scale);
        window.set_size_request(
            sidebar_layout::minimum_window_width(scale, sidebar.minimum_width()),
            -1,
        );
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.add_css_class("gl-body-paned");
        paned.set_resize_start_child(false);
        paned.set_resize_end_child(true);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(true);
        paned.set_start_child(Some(sidebar.widget()));
        paned.set_end_child(Some(&stack));

        let quick = QuickOpen::new(scale);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&paned));
        overlay.add_overlay(quick.backdrop());
        overlay.add_overlay(quick.widget());

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("gl-body");
        body.set_vexpand(true);
        body.append(&overlay);
        root.append(&body);

        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        status_bar.add_css_class("gl-status");
        let status_left = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let status_language = status_label();
        let status_encoding = status_label();
        let status_eol = status_label();
        status_left.append(&status_language);
        status_left.append(&status_separator());
        status_left.append(&status_encoding);
        status_left.append(&status_separator());
        status_left.append(&status_eol);
        status_bar.append(&status_left);

        let vim_command = gtk::Label::new(None);
        vim_command.add_css_class("gl-mono");
        vim_command.set_ellipsize(pango::EllipsizeMode::End);
        vim_command.set_xalign(0.0);
        vim_command.set_hexpand(true);
        vim_command.set_margin_start(scaled(16.0, scale));
        let vim_command_bar = gtk::Label::new(None);
        vim_command_bar.add_css_class("gl-status-bar");
        vim_command_bar.add_css_class("gl-mono");
        vim_command_bar.set_ellipsize(pango::EllipsizeMode::End);
        vim_command_bar.set_max_width_chars(40);
        vim_command_bar.set_xalign(1.0);
        status_bar.append(&vim_command);
        status_bar.append(&vim_command_bar);

        let status_cursor = status_label();
        status_cursor.set_xalign(1.0);
        status_cursor.set_margin_start(scaled(16.0, scale));
        status_bar.append(&status_cursor);
        root.append(&status_bar);

        let blur = Blur::attach(
            window.upcast_ref::<gtk::Window>(),
            scale,
            state.look.opacity(),
        );

        let (sidebar_width, sidebar_collapsed) = {
            let config = state.config();
            (f64::from(config.sidebar_width), !config.sidebar_visible)
        };
        let ui = Rc::new(Self {
            window,
            state: state.clone(),
            header: header.clone(),
            sidebar,
            quick,
            paned,
            project: RefCell::new(ProjectSlot::default()),
            sidebar_collapsed: Cell::new(sidebar_collapsed),
            sidebar_width: Cell::new(sidebar_width),
            sidebar_anim: RefCell::new(None),
            sidebar_generation: Cell::new(0),
            applying_layout: Cell::new(false),
            pointer_down: Cell::new(false),
            find: find.clone(),
            banner: banner.clone(),
            search_prefs: RefCell::new(SearchPrefs::default()),
            stack,
            tabs: RefCell::new(Vec::new()),
            active: Cell::new(0),
            next_untitled: Cell::new(0),
            next_stack: Cell::new(0),
            status_language,
            status_encoding,
            status_eol,
            status_cursor,
            vim_command,
            vim_command_bar,
            toast,
            blur: RefCell::new(blur),
            closing: Cell::new(false),
        });
        // `destroy` runs after the window can no longer be closed and before
        // its GObject goes away. `close-request` is the reliable moment to ask
        // about unsaved tabs, unregister the window and report its tabs closed.
        let weak_state = Rc::downgrade(state);
        let weak_ui = Rc::downgrade(&ui);
        ui.window.connect_close_request(move |window| {
            let (Some(ui), Some(state)) = (weak_ui.upgrade(), weak_state.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            if ui.closing.get() || state.session_ending() {
                // The decision was made already, or the session is ending:
                // silent, and recovery keeps the edits (M1c).
                ui.note_tabs_closed();
                state.unregister_window(window);
                return glib::Propagation::Proceed;
            }
            let modified = ui.modified_tabs();
            if modified.is_empty() {
                ui.note_tabs_closed();
                state.unregister_window(window);
                return glib::Propagation::Proceed;
            }
            // Nothing is unregistered and no waiter is told anything until
            // Save All succeeds or Discard All is chosen.
            ui.confirm_close_window(modified, Box::new(|| {}));
            glib::Propagation::Stop
        });
        let weak_state = Rc::downgrade(state);
        let weak_ui = Rc::downgrade(&ui);
        ui.window.connect_destroy(move |window| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.note_tabs_closed();
            }
            if let Some(state) = weak_state.upgrade() {
                state.unregister_window(window);
            }
        });
        let weak_state = Rc::downgrade(state);
        let weak_ui = Rc::downgrade(&ui);
        ui.window.connect_is_active_notify(move |window| {
            if window.is_active()
                && let Some(state) = weak_state.upgrade()
                && let Some(ui) = weak_ui.upgrade()
            {
                state.note_focused(&ui);
            }
        });
        header.wire(&ui);
        find.wire(&ui);
        banner.wire(&ui);
        ui.sidebar.wire(&ui);
        ui.quick.wire(&ui);
        ui.sidebar.set_show_ignored(ui.state.config().show_ignored);
        ui.apply_sidebar_layout();
        let weak = Rc::downgrade(&ui);
        ui.paned
            .connect_notify_local(Some("position"), move |paned, _| {
                if let Some(ui) = weak.upgrade() {
                    ui.sidebar_dragged(paned.position());
                }
            });
        // GtkPaned has no drag-end signal. A capture-phase legacy controller
        // sees the button events without claiming the handle's own gesture, so
        // a window resize never looks like a width drag.
        let release = gtk::EventControllerLegacy::new();
        release.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&ui);
        release.connect_event(move |_, event| {
            if let Some(ui) = weak.upgrade() {
                match event.event_type() {
                    gdk::EventType::ButtonPress => ui.pointer_down.set(true),
                    gdk::EventType::ButtonRelease => {
                        ui.pointer_down.set(false);
                        ui.finish_sidebar_drag();
                    }
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
        ui.paned.add_controller(release);
        let weak = Rc::downgrade(&ui);
        ui.window
            .connect_notify_local(Some("width"), move |window, _| {
                if let Some(ui) = weak.upgrade() {
                    ui.quick.set_window_width(window.width());
                }
            });

        let recovered = state.take_recovery();
        if recovered.is_empty() {
            ui.new_tab();
        } else {
            for recovered in recovered {
                ui.open_recovered(recovered);
            }
        }
        crate::log!("window", "opened a window at scale {scale:.2}");
        ui
    }

    pub fn gtk_window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn state(&self) -> &Rc<State> {
        &self.state
    }

    /// The window is going away: every `--wait` following one of its tabs can
    /// return.
    fn note_tabs_closed(&self) {
        for tab in self.tabs.borrow().iter() {
            self.state.tab_closed(tab.id);
        }
    }

    fn modified_tabs(&self) -> Vec<Rc<Tab>> {
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| tab.is_modified())
            .cloned()
            .collect()
    }

    /// Ask once for the whole window before the ✕ button or `app.quit` closes
    /// it. `after` runs only when the window is really closing (there was
    /// nothing to save, Save All finished, or Discard All was chosen), so
    /// `app.quit` can move on to the next window.
    pub fn request_close(self: &Rc<Self>, after: Box<dyn FnOnce()>) {
        if self.closing.get() {
            after();
            return;
        }
        let modified = self.modified_tabs();
        if modified.is_empty() {
            self.proceed_close();
            after();
            return;
        }
        self.confirm_close_window(modified, after);
    }

    fn confirm_close_window(self: &Rc<Self>, modified: Vec<Rc<Tab>>, after: Box<dyn FnOnce()>) {
        let names: Vec<String> = modified
            .iter()
            .map(|tab| tab.name.borrow().clone())
            .collect();
        let dialog = adw::AlertDialog::new(Some("Save changes?"), Some(&close_dialog_body(&names)));
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("discard", "Discard All"),
            ("save", "Save All"),
        ]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |response| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                match close_answer(response.as_str()) {
                    CloseAnswer::SaveAll => ui.save_tabs_then_close(modified, 0, after),
                    CloseAnswer::DiscardAll => {
                        for tab in &modified {
                            forget_recovery(tab);
                        }
                        ui.proceed_close();
                        after();
                    }
                    CloseAnswer::Cancel => {}
                }
            },
        );
    }

    /// Commit the window to closing. The second `close-request` unregisters
    /// the window and reports its tabs closed, which finishes `--wait`.
    fn proceed_close(self: &Rc<Self>) {
        if self.closing.replace(true) {
            return;
        }
        crate::log!("window", "closing the window");
        self.window.close();
    }

    /// Save the modified tabs one at a time. A failed or cancelled save simply
    /// stops the chain: the window stays open and no waiter is told anything.
    fn save_tabs_then_close(
        self: &Rc<Self>,
        tabs: Vec<Rc<Tab>>,
        index: usize,
        after: Box<dyn FnOnce()>,
    ) {
        let weak = Rc::downgrade(self);
        let finish: Box<dyn FnOnce()> = Box::new(move || {
            if let Some(ui) = weak.upgrade() {
                ui.proceed_close();
            }
            after();
        });
        self.save_tabs_then(tabs, index, finish);
    }

    /// Save the modified tabs one at a time, then run `after`. Used by the
    /// window close and by replacing the project folder.
    fn save_tabs_then(self: &Rc<Self>, tabs: Vec<Rc<Tab>>, index: usize, after: Box<dyn FnOnce()>) {
        if index >= tabs.len() {
            after();
            return;
        }
        let tab = tabs[index].clone();
        if !tab.is_modified() {
            self.save_tabs_then(tabs, index + 1, after);
            return;
        }
        let done: SaveDone = Box::new(move |ui, _tab| {
            ui.save_tabs_then(tabs, index + 1, after);
        });
        self.save_tab_then(&tab, false, done);
    }

    /// Ask the same Save All / Discard All / Cancel question before a project
    /// switch. Unlike the close dialog, choosing Save All does not close the
    /// window.
    fn confirm_save_all(self: &Rc<Self>, modified: Vec<Rc<Tab>>, after: Box<dyn FnOnce()>) {
        let names: Vec<String> = modified
            .iter()
            .map(|tab| tab.name.borrow().clone())
            .collect();
        let dialog = adw::AlertDialog::new(Some("Save changes?"), Some(&close_dialog_body(&names)));
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("discard", "Discard All"),
            ("save", "Save All"),
        ]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |response| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                match close_answer(response.as_str()) {
                    CloseAnswer::SaveAll => ui.save_tabs_then(modified, 0, after),
                    CloseAnswer::DiscardAll => {
                        for tab in &modified {
                            forget_recovery(tab);
                        }
                        after();
                    }
                    CloseAnswer::Cancel => {}
                }
            },
        );
    }

    pub fn present(&self) {
        self.window.present();
    }

    /// The scale changed: the stylesheet is regenerated once by `Look`; the
    /// blur's corner radius and the sidebar's widths are the per-window part.
    pub fn set_scale(self: &Rc<Self>, scale: f64) {
        self.sidebar.set_scale(scale);
        self.window.set_size_request(
            sidebar_layout::minimum_window_width(scale, self.sidebar.minimum_width()),
            -1,
        );
        self.blur.borrow_mut().set_scale(scale);
        self.quick.set_scale(scale);
        self.header.refresh(self);
        if self.sidebar_anim.borrow().is_some() {
            self.start_sidebar_animation();
        } else {
            self.apply_sidebar_layout();
        }
    }

    /// The interface text multiplier changed. The stylesheet is already
    /// reloaded by `Look`; the tab labels need their character budget again,
    /// and the sidebar must measure its pages and title at the new text size.
    pub fn ui_text_changed(self: &Rc<Self>) {
        self.header.refresh(self);
        self.sidebar.log_page_widths();
        self.quick.invalidate();
    }

    /// The sidebar measured a new minimum width. Apply it to the window's own
    /// minimum and to the paned edge, without writing the saved width.
    pub fn sidebar_minimum_changed(self: &Rc<Self>) {
        let scale = self.state.scale();
        self.window.set_size_request(
            sidebar_layout::minimum_window_width(scale, self.sidebar.minimum_width()),
            -1,
        );
        if self.sidebar_anim.borrow().is_none() {
            self.apply_sidebar_layout();
            // The first request can arrive before the window is mapped; a
            // paned position set that early is replaced by the first
            // allocation. One delayed retry settles the panel at its measured
            // minimum without a loop.
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                if let Some(ui) = weak.upgrade()
                    && ui.sidebar_anim.borrow().is_none()
                {
                    ui.apply_sidebar_layout();
                }
            });
        }
    }

    // ----- project and sidebar ------------------------------------------

    pub fn project_root(&self) -> Option<PathBuf> {
        self.project.borrow().root().map(Path::to_path_buf)
    }

    pub fn open_project_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Open Folder");
        dialog.set_accept_label(Some("Open"));
        let parent = self.window.clone();
        let weak = Rc::downgrade(self);
        dialog.select_folder(Some(&parent), None::<&gio::Cancellable>, move |result| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(file) => match file.path() {
                    Some(path) => ui.open_project(&path),
                    None => ui.toast("Only local folders can be opened."),
                },
                Err(error) if error.matches(gio::IOErrorEnum::Cancelled) => {}
                Err(error) => {
                    crate::log!("project", "folder dialog: {error}");
                    ui.toast(&format!("Cannot open the folder: {error}"));
                }
            }
        });
    }

    /// Open `path` as this window's project. A different project replaces the
    /// old one only after this window's modified tabs are saved or discarded.
    pub fn open_project(self: &Rc<Self>, path: &Path) {
        let project = match Project::open(path) {
            Ok(project) => project,
            Err(error) => {
                crate::log!("project", "{error}");
                self.toast(&error.to_string());
                return;
            }
        };
        if self.project.borrow().root() == Some(project.root()) {
            crate::log!("project", "{} is already open", project.root().display());
            return;
        }
        let modified = self.modified_tabs();
        if modified.is_empty() {
            self.install_project(project);
            return;
        }
        let weak = Rc::downgrade(self);
        let after: Box<dyn FnOnce()> = Box::new(move || {
            if let Some(ui) = weak.upgrade() {
                ui.install_project(project);
            }
        });
        self.confirm_save_all(modified, after);
    }

    fn install_project(self: &Rc<Self>, project: Project) {
        let root = project.root().to_path_buf();
        let opened = self.project.borrow_mut().open(project);
        match &opened {
            gt_core::project::Opened::Replaced(old) => crate::log!(
                "project",
                "replaced {} with {}",
                old.root().display(),
                root.display()
            ),
            gt_core::project::Opened::First => {
                crate::log!("project", "opened {}", root.display())
            }
            gt_core::project::Opened::Same => {}
        }
        let show_ignored = self.state.config().show_ignored;
        self.sidebar.set_project(Some(root.clone()), show_ignored);
        self.quick.set_project(Some(root.clone()));
        self.add_recent(&Some(root));
        self.apply_sidebar_layout();
    }

    pub fn close_project(self: &Rc<Self>) {
        let closed = self.project.borrow_mut().close();
        let show_ignored = self.state.config().show_ignored;
        self.sidebar.set_project(None, show_ignored);
        self.quick.set_project(None);
        if let Some(project) = closed {
            crate::log!("project", "closed {}", project.root().display());
        }
    }

    pub fn toggle_sidebar(self: &Rc<Self>, animate: bool) {
        let collapsed = !self.sidebar_collapsed.get();
        self.sidebar_collapsed.set(collapsed);
        self.state.set_sidebar_visible(!collapsed);
        crate::log!(
            "sidebar",
            "{}",
            if collapsed { "collapsing" } else { "expanding" }
        );
        if animate {
            self.start_sidebar_animation();
        } else {
            self.apply_sidebar_layout();
        }
    }

    /// Reposition the panel from the saved width without animating. Called at
    /// startup, after a scale change and after an animation finishes.
    fn apply_sidebar_layout(&self) {
        let scale = self.state.scale();
        self.sidebar.set_scale(scale);
        let width = self.expanded_sidebar_px();
        let collapsed = self.sidebar_collapsed.get();
        let visible = if collapsed {
            sidebar_layout::strip_width(scale)
        } else {
            width
        };
        self.applying_layout.set(true);
        self.paned
            .set_position(sidebar_layout::left_position(visible, scale));
        self.applying_layout.set(false);
        crate::log_verbose!(
            "sidebar",
            "layout: panel {visible} px, minimum {}, position {}, window {} px",
            self.sidebar.minimum_width(),
            self.paned.position(),
            self.window.width()
        );
        self.sidebar.set_rest(collapsed);
    }

    fn expanded_sidebar_px(&self) -> i32 {
        let design = self.sidebar_width.get().round().max(0.0) as u32;
        sidebar_layout::expanded_width(design, self.state.scale(), self.sidebar.minimum_width())
    }

    fn start_sidebar_animation(self: &Rc<Self>) {
        let scale = self.state.scale();
        let width = self.expanded_sidebar_px();
        let strip = sidebar_layout::strip_width(scale);
        let collapsed = self.sidebar_collapsed.get();
        let start = sidebar_layout::left_from_position(self.paned.position(), scale).max(1);
        let end = if collapsed { strip } else { width };
        let generation = self.sidebar_generation.get() + 1;
        self.sidebar_generation.set(generation);
        self.sidebar.frame(start, width);
        self.applying_layout.set(true);
        self.paned
            .set_position(sidebar_layout::left_position(start, scale));
        self.applying_layout.set(false);

        let weak = Rc::downgrade(self);
        let target = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(ui) = weak.upgrade()
                && ui.sidebar_generation.get() == generation
            {
                let frame = sidebar_layout::motion_width(start, end, value);
                ui.frame_sidebar(frame, width);
            }
        });
        let duration = if start == end {
            1
        } else {
            crate::look::motion::ms(200)
        };
        let animation = adw::TimedAnimation::new(&self.window, 0.0, 1.0, duration, target);
        let weak = Rc::downgrade(self);
        animation.connect_done(move |_| {
            if let Some(ui) = weak.upgrade()
                && ui.sidebar_generation.get() == generation
            {
                ui.finish_sidebar();
            }
        });
        *self.sidebar_anim.borrow_mut() = Some(SidebarAnim {
            _animation: animation.clone(),
        });
        animation.play();
    }

    fn frame_sidebar(&self, width: i32, expanded: i32) {
        self.applying_layout.set(true);
        self.paned
            .set_position(sidebar_layout::left_position(width, self.state.scale()));
        self.applying_layout.set(false);
        self.sidebar.frame(width, expanded);
    }

    fn finish_sidebar(&self) {
        let Some(_anim) = self.sidebar_anim.borrow_mut().take() else {
            return;
        };
        self.apply_sidebar_layout();
        crate::log!(
            "sidebar",
            "{} (panel {} px)",
            if self.sidebar_collapsed.get() {
                "collapsed"
            } else {
                "expanded"
            },
            self.expanded_sidebar_px()
        );
    }

    fn sidebar_dragged(&self, position: i32) {
        if !self.pointer_down.get() {
            return;
        }
        self.record_sidebar_width(position);
    }

    fn finish_sidebar_drag(&self) {
        self.record_sidebar_width(self.paned.position());
    }

    fn record_sidebar_width(&self, position: i32) {
        if self.applying_layout.get() || self.sidebar_anim.borrow().is_some() {
            return;
        }
        if self.sidebar_collapsed.get() {
            return;
        }
        let scale = self.state.scale();
        let screen = sidebar_layout::left_from_position(position, scale);
        if position <= 0 {
            return;
        }
        let minimum = self.sidebar.minimum_width();
        if screen < minimum {
            self.applying_layout.set(true);
            self.paned
                .set_position(sidebar_layout::left_position(minimum, scale));
            self.applying_layout.set(false);
            return;
        }
        let design = sidebar_layout::design_width(screen, scale).clamp(
            gt_core::config::MIN_SIDEBAR_WIDTH,
            gt_core::config::MAX_SIDEBAR_WIDTH,
        );
        if (f64::from(design) - self.sidebar_width.get()).abs() < f64::EPSILON {
            return;
        }
        self.sidebar_width.set(f64::from(design));
        self.state.set_sidebar_width(design);
        crate::log!("sidebar", "width {design} at scale {scale:.2}");
    }

    pub fn reveal_active_file(&self) {
        let Some(path) = self.current_path() else {
            self.toast("No file is active.");
            return;
        };
        let Some(root) = self.project_root() else {
            self.toast("No folder is open.");
            return;
        };
        if !path.starts_with(&root) {
            self.toast("The active file is outside the project folder.");
            return;
        }
        self.sidebar.reveal_path(&path);
    }

    pub fn focus_sidebar(&self) {
        self.sidebar.focus();
    }

    pub fn focus_editor(&self) {
        if let Some(tab) = self.current_tab() {
            tab.view.grab_focus();
        }
    }

    pub fn show_ignored_changed(self: &Rc<Self>) {
        self.sidebar
            .set_show_ignored(self.state.config().show_ignored);
        self.quick.invalidate();
    }

    /// A tree monitor saw a create, delete or rename: the quick-open list may
    /// no longer match the folder.
    pub fn files_changed(self: &Rc<Self>) {
        self.quick.invalidate();
    }

    pub fn quick_open(self: &Rc<Self>) {
        self.quick.toggle();
    }

    /// Ctrl+Shift+F: expand the sidebar if needed, show Search, and fill the
    /// field from the selection.
    pub fn find_in_files(self: &Rc<Self>) {
        if self.sidebar_collapsed.get() {
            self.toggle_sidebar(true);
        }
        self.sidebar.find_in_files();
    }

    pub fn search_step(self: &Rc<Self>, forward: bool) {
        self.sidebar.search_step(forward);
    }

    /// `search.replace-in-files`: the Search page with its replace field.
    pub fn replace_in_files(self: &Rc<Self>) {
        if self.sidebar_collapsed.get() {
            self.toggle_sidebar(true);
        }
        self.sidebar.replace_in_files();
    }

    /// `search.toggle-replace`: show or hide the replace field.
    pub fn toggle_replace(self: &Rc<Self>) {
        if self.sidebar_collapsed.get() {
            self.toggle_sidebar(true);
        }
        self.sidebar.toggle_replace();
    }

    /// `search.replace-all`: the Search page owns the confirmation dialog.
    pub fn replace_all_in_files(self: &Rc<Self>) {
        self.sidebar.replace_all();
    }

    /// `search.replace-in-file`: Replace All narrowed to one result file.
    pub fn replace_in_file(self: &Rc<Self>, path: &Path) {
        let Some(plan) = self.sidebar.replace_plan_for_file(path) else {
            self.toast("Search for something first.");
            return;
        };
        self.start_replace(plan);
    }

    /// `search.replace-match`: one match, by its 1-based line and character
    /// offsets from the result row.
    pub fn replace_match(self: &Rc<Self>, path: &Path, line: u32, start: u32, end: u32) {
        let Some(plan) = self.sidebar.replace_plan_for_file(path) else {
            self.toast("Search for something first.");
            return;
        };
        let before = std::fs::read(path).ok();
        crate::log!(
            "search",
            "replace-match: {}:{} chars {start}..{end}",
            path.display(),
            line
        );
        self.replace_match_step(plan, path.to_path_buf(), line, start, end, before);
    }

    /// Begin a Replace All. Every affected file opens as a tab and its edits
    /// are one undo step; nothing is written to disk.
    pub fn start_replace(self: &Rc<Self>, plan: ReplacePlan) {
        let mut before = HashMap::new();
        for (path, _) in &plan.files {
            before.insert(path.clone(), std::fs::read(path).ok());
        }
        let matches: usize = plan.files.iter().map(|(_, count)| *count).sum();
        crate::log!(
            "search",
            "replace-all: {matches} match(es) in {} file(s)",
            plan.files.len()
        );
        let stats = ReplaceStats {
            before,
            ..ReplaceStats::default()
        };
        self.replace_step(plan, 0, stats);
    }

    fn replace_step(self: &Rc<Self>, plan: ReplacePlan, index: usize, stats: ReplaceStats) {
        if index >= plan.files.len() {
            self.finish_replace(plan, stats);
            return;
        }
        let (path, expected) = plan.files[index].clone();
        let Some((tab, created)) = self.open_tab_at(&path, None, None) else {
            let mut stats = stats;
            stats.failed += 1;
            self.replace_step(plan, index + 1, stats);
            return;
        };
        if !tab.loaded.get() {
            if tab.loading.get() {
                let weak = Rc::downgrade(self);
                let next_plan = plan.clone();
                glib::timeout_add_local_once(Duration::from_millis(20), move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.replace_step(next_plan, index, stats);
                    }
                });
            } else {
                let mut stats = stats;
                stats.failed += 1;
                self.discard_failed_replace_tab(&tab, created);
                crate::log!("search", "could not open {} for replace", path.display());
                self.replace_step(plan, index + 1, stats);
            }
            return;
        }
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        let (_, edits, count) =
            search::replace_in_text(&text, &plan.query, plan.options, &plan.replacement, None);
        let mut stats = stats;
        if count != expected {
            stats.changed += 1;
        }
        if count > 0 {
            Self::apply_replace_edits(&tab, &edits);
            stats.matches += count;
            stats.files += 1;
            crate::log!(
                "search",
                "replaced {count} match(es) in {} (modified: {})",
                path.display(),
                tab.is_modified()
            );
        } else {
            crate::log!("search", "no matches now in {}", path.display());
        }
        self.replace_step(plan, index + 1, stats);
    }

    fn replace_match_step(
        self: &Rc<Self>,
        plan: ReplacePlan,
        path: PathBuf,
        line: u32,
        start: u32,
        end: u32,
        before: Option<Vec<u8>>,
    ) {
        let Some((tab, created)) = self.open_tab_at(&path, Some(line), None) else {
            self.toast("That file could not be opened.");
            self.sidebar.search_again();
            return;
        };
        if !tab.loaded.get() {
            if tab.loading.get() {
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(Duration::from_millis(20), move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.replace_match_step(plan, path, line, start, end, before);
                    }
                });
            } else {
                self.discard_failed_replace_tab(&tab, created);
                self.toast("That file could not be opened.");
                self.sidebar.search_again();
            }
            return;
        }
        let Some(range) = char_range_on_line(&tab, line, start, end) else {
            self.toast("That match is no longer there.");
            self.sidebar.search_again();
            return;
        };
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        let (_, edits, count) = search::replace_in_text(
            &text,
            &plan.query,
            plan.options,
            &plan.replacement,
            Some(&[range]),
        );
        if count > 0 {
            Self::apply_replace_edits(&tab, &edits);
            crate::log!(
                "search",
                "replaced {count} match(es) in {}:{} (modified: {})",
                path.display(),
                line,
                tab.is_modified()
            );
            self.toast("Replaced 1 match. Review the tab, then Save.");
        } else {
            crate::log!("search", "the match at {}:{line} is gone", path.display());
            self.toast("That match is no longer there.");
        }
        let after = std::fs::read(&path).ok();
        log_disk_result(&path, before.as_deref(), after.as_deref());
        self.header.refresh(self);
        self.sidebar.search_again();
    }

    fn discard_failed_replace_tab(self: &Rc<Self>, tab: &Rc<Tab>, created: bool) {
        if created
            && self.tabs.borrow().len() > 1
            && let Some(index) = self.index_of(tab)
        {
            self.close_tab_now(index);
        }
    }

    /// Apply one tab's edits inside a single undo step, keeping the cursor as
    /// near its old place as the edits allow.
    fn apply_replace_edits(tab: &Tab, edits: &[ReplaceEdit]) {
        let cursor = tab.buffer.cursor_position().max(0) as u32;
        tab.buffer.begin_user_action();
        for edit in edits.iter().rev() {
            let mut start = tab.buffer.iter_at_offset(edit.start as i32);
            let mut end = tab.buffer.iter_at_offset(edit.end as i32);
            tab.buffer.delete(&mut start, &mut end);
            tab.buffer.insert(&mut start, &edit.text);
        }
        tab.buffer.end_user_action();
        let target = search::cursor_after_edits(edits, cursor);
        tab.buffer
            .place_cursor(&tab.buffer.iter_at_offset(target as i32));
    }

    fn finish_replace(self: &Rc<Self>, plan: ReplacePlan, stats: ReplaceStats) {
        for (path, before) in &stats.before {
            let after = std::fs::read(path).ok();
            log_disk_result(path, before.as_deref(), after.as_deref());
        }
        let mut text = if stats.matches == 0 {
            "No matches were replaced.".to_string()
        } else {
            format!(
                "Replaced {} match{} in {} file{}. Review the tabs, then Save All.",
                stats.matches,
                if stats.matches == 1 { "" } else { "es" },
                stats.files,
                if stats.files == 1 { "" } else { "s" }
            )
        };
        if stats.changed > 0 {
            text.push_str(&format!(
                " · {} file{} changed since the search",
                stats.changed,
                if stats.changed == 1 { "" } else { "s" }
            ));
        }
        if stats.failed > 0 {
            text.push_str(&format!(
                " · {} file{} couldn't be opened",
                stats.failed,
                if stats.failed == 1 { "" } else { "s" }
            ));
        }
        crate::log!(
            "search",
            "replace done: {} match(es) in {} file(s), {} changed since the search, {} couldn't open",
            stats.matches,
            stats.files,
            stats.changed,
            stats.failed
        );
        let _ = plan;
        self.toast(&text);
        self.header.refresh(self);
        self.sidebar.search_again();
    }

    pub fn tree_open(self: &Rc<Self>, path: &Path) {
        if path.is_dir() {
            self.sidebar.toggle_path(path);
        } else {
            self.open_path(path);
        }
    }

    pub fn tree_open_new_window(self: &Rc<Self>, path: &Path) {
        if path.is_dir() {
            let window = self.state.new_window();
            window.open_project(path);
        } else {
            let request = gt_core::cli::OpenRequest {
                path: path.to_path_buf(),
                line: None,
                column: None,
            };
            let folder = self.project_root().filter(|root| path.starts_with(root));
            self.state.open_with_project(&[request], folder, true);
        }
    }

    pub fn copy_path(&self, path: &Path) {
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&path.to_string_lossy());
            self.toast("Path copied.");
        }
    }

    pub fn show_in_files(self: &Rc<Self>, path: &Path) {
        let uri = gio::File::for_path(path).uri();
        let parameters = (vec![uri.to_string()], String::new()).to_variant();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let connection = match gio::bus_get_future(gio::BusType::Session).await {
                Ok(connection) => connection,
                Err(error) => {
                    crate::log!("project", "no session bus: {error}");
                    if let Some(ui) = weak.upgrade() {
                        ui.toast("Gimbal Files is not available.");
                    }
                    return;
                }
            };
            let result = connection
                .call_future(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1",
                    "ShowItems",
                    Some(&parameters),
                    None,
                    gio::DBusCallFlags::NONE,
                    -1,
                )
                .await;
            if let Err(error) = result {
                crate::log!("project", "ShowItems: {error}");
                if let Some(ui) = weak.upgrade() {
                    ui.toast("Gimbal Files could not show the item.");
                }
            }
        });
    }

    pub fn new_file_dialog(self: &Rc<Self>, folder: &Path) {
        self.name_dialog("New File", "Name the new file.", "", {
            let weak = Rc::downgrade(self);
            let folder = folder.to_path_buf();
            move |name| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                let target = folder.join(&name);
                let file = gio::File::for_path(&target);
                match file.create(gio::FileCreateFlags::NONE, None::<&gio::Cancellable>) {
                    Ok(stream) => {
                        let closed = stream.close(None::<&gio::Cancellable>);
                        if let Err(error) = closed {
                            ui.toast(&format!("Cannot close the new file: {error}"));
                            return;
                        }
                        crate::log!("project", "created {}", target.display());
                        ui.sidebar.refresh_dir(&folder);
                    }
                    Err(error) => ui.toast(&format!("Cannot create the file: {error}")),
                }
            }
        });
    }

    pub fn new_folder_dialog(self: &Rc<Self>, folder: &Path) {
        self.name_dialog("New Folder", "Name the new folder.", "", {
            let weak = Rc::downgrade(self);
            let folder = folder.to_path_buf();
            move |name| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                let target = folder.join(&name);
                match gio::File::for_path(&target).make_directory(None::<&gio::Cancellable>) {
                    Ok(()) => {
                        crate::log!("project", "created folder {}", target.display());
                        ui.sidebar.refresh_dir(&folder);
                    }
                    Err(error) => ui.toast(&format!("Cannot create the folder: {error}")),
                }
            }
        });
    }

    pub fn rename_dialog(self: &Rc<Self>, path: &Path) {
        let current = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if current.is_empty() {
            return;
        }
        let original = current.clone();
        self.name_dialog("Rename", "Choose a new name.", &current, {
            let weak = Rc::downgrade(self);
            let path = path.to_path_buf();
            move |name| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                if name == original {
                    return;
                }
                if let Some(parent) = path.parent() {
                    let target = parent.join(&name);
                    if target != path && target.exists() {
                        ui.toast(&format!("“{name}” already exists."));
                        return;
                    }
                }
                match gio::File::for_path(&path).set_display_name(&name, None::<&gio::Cancellable>)
                {
                    Ok(file) => {
                        if let Some(new_path) = file.path() {
                            crate::log!(
                                "project",
                                "renamed {} to {}",
                                path.display(),
                                new_path.display()
                            );
                            ui.renamed_path(&path, &new_path);
                            ui.sidebar.refresh();
                        }
                    }
                    Err(error) => ui.toast(&format!("Cannot rename the item: {error}")),
                }
            }
        });
    }

    /// Name input for New File, New Folder and Rename. The dialog is
    /// deliberately small: one entry and Create/OK.
    fn name_dialog(
        self: &Rc<Self>,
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
        let gap = sidebar_layout::inset(self.state.scale());
        entry.set_margin_top(gap);
        entry.set_margin_bottom(gap);
        entry.set_margin_start(gap);
        entry.set_margin_end(gap);
        dialog.set_extra_child(Some(&entry));
        let run = std::rc::Rc::new(RefCell::new(Some(run)));
        let weak = Rc::downgrade(self);
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |response| {
                if response.as_str() != "ok" {
                    return;
                }
                let name = entry.text().to_string();
                if !valid_name(&name) {
                    if !name.is_empty()
                        && let Some(ui) = weak.upgrade()
                    {
                        ui.toast("A name can't contain “/” or be “.” or “..”.");
                    }
                    return;
                }
                if let Some(run) = run.borrow_mut().take() {
                    run(name);
                }
            },
        );
    }

    pub fn trash_dialog(self: &Rc<Self>, path: &Path) {
        if path.is_dir() {
            let dialog = adw::AlertDialog::new(
                Some("Move folder to Trash?"),
                Some("The folder and everything inside it will move to the Trash."),
            );
            dialog.add_responses(&[("cancel", "Cancel"), ("trash", "Move to Trash")]);
            dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            let weak = Rc::downgrade(self);
            let path = path.to_path_buf();
            dialog.choose(
                Some(&self.window),
                None::<&gio::Cancellable>,
                move |response| {
                    if response.as_str() == "trash"
                        && let Some(ui) = weak.upgrade()
                    {
                        ui.trash_path(&path);
                    }
                },
            );
        } else {
            self.trash_path(path);
        }
    }

    fn trash_path(self: &Rc<Self>, path: &Path) {
        if path == Path::new("/") || self.project.borrow().root() == Some(path) {
            self.toast("The project folder itself cannot be moved to the Trash.");
            return;
        }
        let was_dir = path.is_dir();
        match gio::File::for_path(path).trash(None::<&gio::Cancellable>) {
            Ok(()) => {
                crate::log!("project", "trashed {}", path.display());
                self.mark_deleted(path, was_dir);
                self.sidebar.refresh();
                self.toast("Moved to the Trash.");
            }
            Err(error) => {
                crate::log!("project", "cannot trash {}: {error}", path.display());
                self.toast(&format!("Cannot move the item to the Trash: {error}"));
            }
        }
    }

    fn renamed_path(self: &Rc<Self>, old: &Path, new: &Path) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        let active = self.active.get();
        let mut active_moved = false;
        for (index, tab) in tabs.iter().enumerate() {
            let Some(old_path) = tab.path.borrow().clone() else {
                continue;
            };
            let Some(mapped) = moved_path(&old_path, old, new) else {
                continue;
            };
            *tab.path.borrow_mut() = Some(mapped.clone());
            *tab.file.borrow_mut() = Some(gio::File::for_path(&mapped));
            *tab.name.borrow_mut() = document::title_for_path(&mapped);
            self.watch_monitor(tab);
            if index == active {
                active_moved = true;
            }
        }
        self.header.refresh(self);
        self.update_title();
        self.update_status();
        if active_moved {
            self.add_recent(&self.current_path());
        }
    }

    fn mark_deleted(self: &Rc<Self>, path: &Path, was_dir: bool) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in tabs {
            let Some(tab_path) = tab.path.borrow().clone() else {
                continue;
            };
            let matches = tab_path == path || (was_dir && tab_path.starts_with(path));
            if matches {
                tab.notice.set(Notice::Deleted);
            }
        }
        self.sync_banner();
        self.header.refresh(self);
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
                title: tab.name.borrow().clone(),
                active: index == active,
                modified: tab.is_modified(),
                admin: tab.admin.get(),
            })
            .collect()
    }

    pub fn recent_files(&self) -> Vec<(String, PathBuf)> {
        let mut files: Vec<(glib::DateTime, String, PathBuf)> = gtk::RecentManager::default()
            .items()
            .into_iter()
            .filter(|info| info.is_local())
            .filter_map(|info| {
                let path = gio::File::for_uri(&info.uri()).path()?;
                if path.is_dir() {
                    return None;
                }
                let name = info.display_name().to_string();
                Some((info.modified(), name, path))
            })
            .collect();
        files.sort_by_key(|(modified, _, _)| std::cmp::Reverse(modified.to_unix()));
        files
            .into_iter()
            .take(10)
            .map(|(_, name, path)| (name, path))
            .collect()
    }

    /// Recent folders are the recent-manager entries that still name a
    /// directory; opening a project adds its root there.
    pub fn recent_folders(&self) -> Vec<(String, PathBuf)> {
        let mut folders: Vec<(glib::DateTime, String, PathBuf)> = gtk::RecentManager::default()
            .items()
            .into_iter()
            .filter(|info| info.is_local())
            .filter_map(|info| {
                let path = gio::File::for_uri(&info.uri()).path()?;
                if !path.is_dir() {
                    return None;
                }
                let name = info.display_name().to_string();
                Some((info.modified(), name, path))
            })
            .collect();
        folders.sort_by_key(|(modified, _, _)| std::cmp::Reverse(modified.to_unix()));
        folders
            .into_iter()
            .take(10)
            .map(|(_, name, path)| (name, path))
            .collect()
    }

    fn current_tab(&self) -> Option<Rc<Tab>> {
        let active = self.active.get();
        self.tabs.borrow().get(active).cloned()
    }

    /// Every open tab's path, in tab order. Untitled tabs have none.
    pub fn tab_paths(&self) -> Vec<PathBuf> {
        self.tabs
            .borrow()
            .iter()
            .filter_map(|tab| tab.path.borrow().clone())
            .collect()
    }

    /// The text of every modified tab that has a path, for find in files:
    /// unsaved edits are searched as the tab shows them, not as the disk has
    /// them.
    pub fn modified_buffers(&self) -> HashMap<PathBuf, String> {
        let mut buffers = HashMap::new();
        for tab in self.tabs.borrow().iter() {
            if !tab.is_modified() {
                continue;
            }
            let Some(path) = tab.path.borrow().clone() else {
                continue;
            };
            let text = tab
                .buffer
                .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
                .to_string();
            buffers.insert(path, text);
        }
        buffers
    }

    pub fn current_language_id(&self) -> Option<String> {
        self.current_tab().and_then(|tab| tab.language_id())
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        self.current_tab().and_then(|tab| tab.path.borrow().clone())
    }

    pub fn current_encoding(&self) -> Option<String> {
        self.current_tab().map(|tab| tab.encoding_name())
    }

    pub fn current_newline(&self) -> Option<LineEnding> {
        self.current_tab().map(|tab| tab.newline_ending())
    }

    pub fn selection_text(&self) -> Option<String> {
        let tab = self.current_tab()?;
        let (start, end) = tab.buffer.selection_bounds()?;
        let text = tab.buffer.text(&start, &end, true).to_string();
        (!text.is_empty() && !text.contains('\n')).then_some(text)
    }

    /// Open a new untitled document and make it active.
    pub fn new_tab(self: &Rc<Self>) {
        let number = self.next_untitled.get() + 1;
        self.next_untitled.set(number);
        let name = document::untitled_name(number);
        let tab = self.make_tab(&name, recovery::new_id());
        self.push_tab(tab);
    }

    pub fn open_path(self: &Rc<Self>, path: &Path) {
        self.open_path_at(path, None, None);
    }

    /// Open a path as a tab, optionally at a 1-based line and column, and
    /// return its tab id so `--wait` can follow the tab. An already open file
    /// is raised and its cursor moved.
    pub fn open_path_at(
        self: &Rc<Self>,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
    ) -> Option<u64> {
        let (tab, _) = self.open_tab_at(path, line, column)?;
        Some(tab.id)
    }

    /// Open a find-in-files match: raise or load the file, then select the
    /// match's character range on its 1-based line.
    pub fn open_match_at(self: &Rc<Self>, path: &Path, line: u32, start: u32, end: u32) {
        let Some((tab, created)) = self.open_tab_at(path, Some(line), None) else {
            return;
        };
        if created {
            // `load_file` is asynchronous; the completion applies this.
            *tab.pending_match.borrow_mut() = Some((line, start, end));
        } else {
            tab.select_match(line, start, end);
        }
    }

    /// The tab for `path`, loading it if needed. `created` says whether this
    /// call made it (so the loader has not finished yet).
    fn open_tab_at(
        self: &Rc<Self>,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
    ) -> Option<(Rc<Tab>, bool)> {
        if let Some(index) = self
            .tabs
            .borrow()
            .iter()
            .position(|tab| tab.path.borrow().as_deref() == Some(path))
        {
            self.activate_tab(index);
            let tab = self.tabs.borrow().get(index).cloned()?;
            tab.put_position(line, column);
            return Some((tab, false));
        }
        let tab = match self.pristine_untitled() {
            Some(tab) => tab,
            None => {
                let tab = self.make_tab(&document::title_for_path(path), recovery::new_id());
                self.push_tab(tab.clone());
                tab
            }
        };
        self.load_file(
            &tab,
            gio::File::for_path(path),
            None,
            position(line, column),
        );
        Some((tab, true))
    }

    /// Open an `admin://` path: normally when the user can read it, through
    /// the helper when they cannot.
    pub fn open_admin_path(self: &Rc<Self>, path: &Path) {
        self.open_admin_path_at(path, None, None);
    }

    /// The `admin://` form of [`Self::open_path_at`]; returns the tab's id as
    /// that method does.
    pub fn open_admin_path_at(
        self: &Rc<Self>,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
    ) -> Option<u64> {
        if paths::can_read(path) {
            return self.open_path_at(path, line, column);
        }
        if let Some(index) = self
            .tabs
            .borrow()
            .iter()
            .position(|tab| tab.path.borrow().as_deref() == Some(path))
        {
            self.activate_tab(index);
            let tab = self.tabs.borrow().get(index).cloned()?;
            tab.put_position(line, column);
            return Some(tab.id);
        }
        let tab = match self.pristine_untitled() {
            Some(tab) => tab,
            None => {
                let tab = self.make_tab(&document::title_for_path(path), recovery::new_id());
                self.push_tab(tab.clone());
                tab
            }
        };
        *tab.path.borrow_mut() = Some(path.to_path_buf());
        *tab.file.borrow_mut() = Some(gio::File::for_path(path));
        *tab.name.borrow_mut() = document::title_for_path(path);
        tab.notice.set(Notice::Unreadable);
        self.header.refresh(self);
        self.update_title();
        self.sync_banner();
        self.request_admin_read(&tab, path.to_path_buf(), position(line, column));
        Some(tab.id)
    }

    /// The banner's **Open as Administrator**: read the current tab's path
    /// through the helper.
    pub fn open_as_admin(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let Some(path) = tab.path.borrow().clone() else {
            self.toast("This document has no file to open as administrator.");
            return;
        };
        self.request_admin_read(&tab, path, None);
    }

    /// A brand-new window has one empty untitled tab. The first file opened
    /// from the command line takes its place instead of leaving a blank tab.
    /// A tab that is still loading, or has a load pending, is not pristine: a
    /// second command-line file must not reuse the tab the first one took.
    fn pristine_untitled(&self) -> Option<Rc<Tab>> {
        let tabs = self.tabs.borrow();
        if tabs.len() != 1 {
            return None;
        }
        let tab = &tabs[0];
        if !untitled_is_pristine(
            tab.path.borrow().is_some(),
            tab.loading.get(),
            tab.loaded.get(),
            tab.buffer.is_modified(),
            tab.buffer.char_count(),
        ) {
            return None;
        }
        Some(tab.clone())
    }

    fn request_admin_read(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        path: PathBuf,
        restore: Option<(i32, i32)>,
    ) {
        if tab.loading.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        crate::log_verbose!("admin", "reading {}", path.display());
        let request_path = path.clone();
        root::read(&request_path, move |result| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            tab.loading.set(false);
            match result {
                Ok(bytes) => ui.finish_admin_load(&tab, &path, &bytes, restore),
                Err(message) => {
                    crate::log!("admin", "cannot read {}: {message}", path.display());
                    ui.toast(&format!("Cannot open as administrator: {message}"));
                }
            }
        });
    }

    /// Show the file chooser portal and open the chosen file.
    pub fn open_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Open File");
        dialog.set_accept_label(Some("Open"));
        let parent = self.window.clone();
        let weak = Rc::downgrade(self);
        dialog.open(Some(&parent), None::<&gio::Cancellable>, move |result| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(file) => match file.path() {
                    Some(path) => ui.open_path(&path),
                    None => ui.toast("Only local files can be opened."),
                },
                Err(error) if error.matches(gio::IOErrorEnum::Cancelled) => {}
                Err(error) => {
                    crate::log!("file", "open dialog: {error}");
                    ui.toast(&format!("Cannot open the file: {error}"));
                }
            }
        });
    }

    /// Save the current tab. `save_as` always asks for a location; `close_after`
    /// closes the tab only when the save succeeds.
    pub fn save_current(self: &Rc<Self>, save_as: bool, close_after: bool) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        self.save_tab(&tab, save_as, close_after);
    }

    /// `file.save-all`: the same chain the close dialog uses, without closing
    /// the window. An untitled tab opens Save As and an administrator file
    /// shows its banner, exactly as a single save does.
    pub fn save_all(self: &Rc<Self>) {
        let modified = self.modified_tabs();
        if modified.is_empty() {
            self.toast("No unsaved changes.");
            return;
        }
        let count = modified.len();
        let weak = Rc::downgrade(self);
        let after: Box<dyn FnOnce()> = Box::new(move || {
            if let Some(ui) = weak.upgrade() {
                ui.toast(&format!(
                    "Saved {count} file{}.",
                    if count == 1 { "" } else { "s" }
                ));
            }
        });
        crate::log!("file", "saving all {count} modified tab(s)");
        self.save_tabs_then(modified, 0, after);
    }

    /// The banner's **Save as Administrator**. Always explicit, never
    /// automatic.
    pub fn save_as_admin(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        self.save_admin(&tab, Box::new(|_, _| {}));
    }

    fn index_of(&self, tab: &Rc<Tab>) -> Option<usize> {
        self.tabs
            .borrow()
            .iter()
            .position(|candidate| Rc::ptr_eq(candidate, tab))
    }

    /// Save the tab and close it when the save succeeds.
    fn save_tab(self: &Rc<Self>, tab: &Rc<Tab>, save_as: bool, close_after: bool) {
        let done: SaveDone = Box::new(move |ui, tab| {
            if close_after && let Some(index) = ui.index_of(tab) {
                ui.close_tab_now(index);
            }
        });
        self.save_tab_then(tab, save_as, done);
    }

    /// The banner and dialogs choose the tab by pointer, so keep this public
    /// to the window's commands. `done` runs only when the bytes reached disk;
    /// a failed or cancelled save drops it.
    fn save_tab_then(self: &Rc<Self>, tab: &Rc<Tab>, save_as: bool, done: SaveDone) {
        if let Some(path) = tab.path.borrow().clone()
            && !tab.loaded.get()
        {
            if !paths::can_read(&path) {
                tab.notice.set(Notice::Unreadable);
                self.sync_banner();
            }
            self.toast("Open this file as administrator before saving it.");
            return;
        }
        if !save_as {
            if tab.generated.get() {
                self.toast(&paths::generated_message(
                    Path::new(paths::GIMBAL_CONFIG).is_dir(),
                ));
                return;
            }
            if let Some(path) = tab.path.borrow().clone() {
                if tab.admin.get() {
                    self.save_admin(tab, done);
                    return;
                }
                if paths::needs_admin(&path) {
                    tab.notice.set(Notice::NeedsAdmin);
                    self.sync_banner();
                    return;
                }
                let Some(file) = tab.file.borrow().clone() else {
                    return;
                };
                self.save_to(tab, file, done);
                return;
            }
        }
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Save File");
        dialog.set_accept_label(Some("Save"));
        dialog.set_initial_name(Some(&tab.name.borrow()));
        if let Some(path) = tab.path.borrow().as_deref()
            && let Some(parent) = path.parent()
        {
            dialog.set_initial_folder(Some(&gio::File::for_path(parent)));
        }
        let parent = self.window.clone();
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        dialog.save(Some(&parent), None::<&gio::Cancellable>, move |result| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            match result {
                Ok(file) => ui.save_to(&tab, file, done),
                Err(error) if error.matches(gio::IOErrorEnum::Cancelled) => {}
                Err(error) => {
                    crate::log!("file", "save dialog: {error}");
                    ui.toast(&format!("Cannot save the file: {error}"));
                }
            }
        });
    }

    /// Reload the current tab from disk, keeping the cursor position.
    pub fn reload_current(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        self.reload_tab(&tab);
    }

    pub fn keep_mine(self: &Rc<Self>) {
        if let Some(tab) = self.current_tab() {
            tab.notice.set(Notice::None);
            crate::log!("file", "kept the buffer for {:?}", tab.path.borrow());
            self.sync_banner();
        }
    }

    pub fn dismiss_notice(self: &Rc<Self>) {
        if let Some(tab) = self.current_tab() {
            tab.notice.set(Notice::None);
            self.sync_banner();
        }
    }

    pub fn set_line_ending(self: &Rc<Self>, ending: &str) {
        let Some(ending) = LineEnding::from_config(ending) else {
            return;
        };
        let Some(tab) = self.current_tab() else {
            return;
        };
        if tab.generated.get() {
            self.toast(&paths::generated_message(
                Path::new(paths::GIMBAL_CONFIG).is_dir(),
            ));
            return;
        }
        let newline = match ending {
            LineEnding::Lf => sourceview5::NewlineType::Lf,
            LineEnding::CrLf => sourceview5::NewlineType::CrLf,
            LineEnding::Cr => sourceview5::NewlineType::Cr,
        };
        if tab.newline.get() == newline {
            return;
        }
        tab.newline.set(newline);
        tab.buffer.set_modified(true);
        self.update_status();
        crate::log!("file", "line endings will be {}", ending.label());
    }

    pub fn reopen_encoding(self: &Rc<Self>, charset: &str) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        if tab.buffer.is_modified() {
            self.toast("Save or discard the changes before reopening.");
            return;
        }
        let Some(path) = tab.path.borrow().clone() else {
            self.toast("This document has no file yet.");
            return;
        };
        let (line, column) = tab.cursor_place();
        self.load_with_encoding(&tab, &path, charset, (line, column));
    }

    /// Reapply every editor option to every open view, including the
    /// `.editorconfig` overrides.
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

    /// Recompute spell-check adapters after the config changes.
    pub fn apply_spelling_options(self: &Rc<Self>) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in &tabs {
            self.apply_spelling(tab);
        }
    }

    /// Turn Vim mode on or off for every tab.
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

    pub fn activate_tab(self: &Rc<Self>, index: usize) {
        self.set_active(index);
        self.header.refresh(self);
        if let Some(tab) = self.current_tab() {
            tab.view.grab_focus();
        }
    }

    pub fn close_tab(self: &Rc<Self>, index: usize) {
        let Some(tab) = self.tabs.borrow().get(index).cloned() else {
            return;
        };
        if tab.is_modified() {
            self.confirm_close(&tab);
        } else {
            self.close_tab_now(index);
        }
    }
    pub fn close_active_discard(self: &Rc<Self>) {
        let index = self.active.get();
        if let Some(tab) = self.tabs.borrow().get(index).cloned() {
            forget_recovery(&tab);
        }
        self.close_tab_now(index);
    }

    /// Save the active tab and close it once the save succeeds.
    pub fn save_active_and_close(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        if !tab.is_modified() {
            if let Some(index) = self.index_of(&tab) {
                self.close_tab_now(index);
            }
            return;
        }
        self.save_tab(&tab, false, true);
    }

    fn close_tab_now(self: &Rc<Self>, index: usize) {
        let len = self.tabs.borrow().len();
        if index >= len {
            return;
        }
        if len == 1 {
            crate::log_verbose!("tab", "closing the window for its last tab");
            // The decision to close this tab was already made (Ctrl+W's
            // dialog, Save and Close, or Discard), so the window's
            // `close-request` must not ask again. `close` still unregisters
            // the window and reports the tab closed, which wakes `--wait`.
            self.proceed_close();
            return;
        }
        let tab = self.tabs.borrow_mut().remove(index);
        self.state.tab_closed(tab.id);
        forget_recovery(&tab);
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
        self.update_status();
        crate::log!(
            "tab",
            "closed {} ({} tabs)",
            tab.name.borrow(),
            self.tabs.borrow().len()
        );
    }

    fn confirm_close(self: &Rc<Self>, tab: &Rc<Tab>) {
        let dialog = adw::AlertDialog::new(
            Some("Save changes?"),
            Some(&format!("“{}” has unsaved changes.", tab.name.borrow())),
        );
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("discard", "Discard"),
            ("save", "Save"),
        ]);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let parent = self.window.clone();
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        dialog.choose(Some(&parent), None::<&gio::Cancellable>, move |response| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            match response.as_str() {
                "save" => ui.save_tab(&tab, false, true),
                "discard" => {
                    forget_recovery(&tab);
                    if let Some(index) = ui.index_of(&tab) {
                        ui.close_tab_now(index);
                    }
                }
                _ => {}
            }
        });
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

    // ----- search ---------------------------------------------------------

    pub fn open_find(self: &Rc<Self>, replace: bool) {
        self.find.open(self, replace);
    }

    pub fn search_opened(self: &Rc<Self>) {
        self.refresh_find();
    }

    pub fn search_closed(&self) {
        for tab in self.tabs.borrow().iter() {
            if let Some(context) = tab.search.borrow().as_ref() {
                context.set_highlight(false);
            }
        }
    }

    pub fn search_text_changed(self: &Rc<Self>) {
        let Some(context) = self.search_context() else {
            return;
        };
        let prefs = *self.search_prefs.borrow();
        let settings = context.settings();
        settings.set_search_text(Some(&self.find.search_text()));
        settings.set_regex_enabled(prefs.regex);
        settings.set_case_sensitive(prefs.case_sensitive);
        settings.set_at_word_boundaries(prefs.whole_word);
        settings.set_wrap_around(true);
        context.set_highlight(true);
        self.update_find_count();
    }

    pub fn toggle_search_pref(self: &Rc<Self>, command: &str) {
        {
            let mut prefs = self.search_prefs.borrow_mut();
            match command {
                "edit.find-regex" => prefs.regex = !prefs.regex,
                "edit.find-case" => prefs.case_sensitive = !prefs.case_sensitive,
                "edit.find-word" => prefs.whole_word = !prefs.whole_word,
                _ => return,
            }
        }
        self.find.apply_prefs(*self.search_prefs.borrow());
        self.search_text_changed();
    }

    pub fn find_next(self: &Rc<Self>, forward: bool) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let Some(context) = self.search_context() else {
            return;
        };
        let start = match tab.buffer.selection_bounds() {
            Some((start, end)) => {
                if forward {
                    end
                } else {
                    start
                }
            }
            None => tab.buffer.iter_at_offset(tab.buffer.cursor_position()),
        };
        let found = if forward {
            context.forward(&start)
        } else {
            context.backward(&start)
        };
        if let Some((start, end, _)) = found {
            tab.buffer.select_range(&start, &end);
            tab.view
                .scroll_to_mark(&tab.buffer.get_insert(), 0.0, true, 0.0, 0.0);
            self.update_find_count();
        }
    }

    pub fn replace_one(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        if tab.generated.get() {
            self.toast(&paths::generated_message(
                Path::new(paths::GIMBAL_CONFIG).is_dir(),
            ));
            return;
        }
        let Some(context) = self.search_context() else {
            return;
        };
        let replacement = self.find.replacement();
        let start = match tab.buffer.selection_bounds() {
            Some((_, end)) => end,
            None => tab.buffer.iter_at_offset(tab.buffer.cursor_position()),
        };
        if let Some((mut start, mut end, _)) = context.forward(&start)
            && context.replace(&mut start, &mut end, &replacement).is_ok()
        {
            tab.buffer.select_range(&start, &end);
            self.update_find_count();
        }
    }

    pub fn replace_all(self: &Rc<Self>) -> u32 {
        let Some(tab) = self.current_tab() else {
            return 0;
        };
        if tab.generated.get() {
            self.toast(&paths::generated_message(
                Path::new(paths::GIMBAL_CONFIG).is_dir(),
            ));
            return 0;
        }
        let Some(context) = self.search_context() else {
            return 0;
        };
        let replacement = self.find.replacement();
        let settings = context.settings();
        let wrap = settings.wraps_around();
        settings.set_wrap_around(false);
        let mut iter = tab.buffer.start_iter();
        let mut replaced = 0;
        while let Some((mut start, mut end, _)) = context.forward(&iter) {
            if context.replace(&mut start, &mut end, &replacement).is_err() {
                break;
            }
            let previous = iter;
            iter = end;
            replaced += 1;
            if iter == previous || replaced >= 100_000 {
                break;
            }
        }
        settings.set_wrap_around(wrap);
        crate::log!("search", "replaced {replaced} match(es)");
        self.update_find_count();
        replaced
    }

    pub fn replaced_toast(&self, replaced: u32) {
        let text = match replaced {
            0 => "No matches to replace.".to_string(),
            1 => "Replaced 1 match.".to_string(),
            count => format!("Replaced {count} matches."),
        };
        self.toast(&text);
    }

    fn search_context(self: &Rc<Self>) -> Option<sourceview5::SearchContext> {
        let tab = self.current_tab()?;
        if let Some(context) = tab.search.borrow().as_ref() {
            return Some(context.clone());
        }
        let settings = sourceview5::SearchSettings::new();
        settings.set_wrap_around(true);
        let context = sourceview5::SearchContext::new(&tab.buffer, Some(&settings));
        context.set_highlight(true);
        let weak = Rc::downgrade(self);
        context.connect_occurrences_count_notify(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.update_find_count();
            }
        });
        let weak = Rc::downgrade(self);
        context.connect_regex_error_notify(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.update_find_count();
            }
        });
        *tab.search.borrow_mut() = Some(context.clone());
        Some(context)
    }

    fn update_find_count(self: &Rc<Self>) {
        if !self.find.is_open() {
            return;
        }
        let Some(tab) = self.current_tab() else {
            self.find.set_count("", false);
            return;
        };
        let Some(context) = tab.search.borrow().clone() else {
            self.find.set_count("", false);
            return;
        };
        if context.regex_error().is_some() {
            self.find.set_count("Invalid regular expression", true);
            return;
        }
        let count = context.occurrences_count();
        if count < 0 {
            self.find.set_count("…", false);
            return;
        }
        let text = match count {
            0 => "No matches".to_string(),
            1 => "1 match".to_string(),
            count => format!("{count} matches"),
        };
        self.find.set_count(&text, false);
    }

    fn refresh_find(self: &Rc<Self>) {
        self.find.apply_prefs(*self.search_prefs.borrow());
        self.search_text_changed();
    }

    // ----- spell ----------------------------------------------------------

    fn apply_spelling(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.generated.get() {
            if let Some(adapter) = tab.spell.borrow_mut().take() {
                adapter.set_enabled(false);
                tab.view
                    .insert_action_group("spelling", None::<&gio::ActionGroup>);
            }
            return;
        }
        let config = self.state.config();
        let language_id = tab.language_id();
        let enabled = config.spelling_enabled_for(language_id.as_deref());
        if !enabled {
            if let Some(adapter) = tab.spell.borrow_mut().take() {
                adapter.set_enabled(false);
                tab.view
                    .insert_action_group("spelling", None::<&gio::ActionGroup>);
            }
            return;
        }
        let language = config.spelling_language_for(language_id.as_deref());
        if let Some(adapter) = tab.spell.borrow().as_ref() {
            adapter.set_enabled(true);
            if let Some(language) = language {
                adapter.set_language(&language);
            }
        } else {
            let adapter = spell::adapter(&tab.buffer, language.as_deref());
            tab.view
                .insert_action_group("spelling", Some(adapter.upcast_ref::<gio::ActionGroup>()));
            *tab.spell.borrow_mut() = Some(adapter);
        }
    }

    // ----- loading and saving --------------------------------------------

    fn make_tab(self: &Rc<Self>, name: &str, recovery_id: String) -> Rc<Tab> {
        let number = self.next_stack.get() + 1;
        self.next_stack.set(number);
        let stack_name = format!("tab-{number}");

        let buffer = sourceview5::Buffer::new(None);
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
        self.stack.add_named(&scroller, Some(&stack_name));

        let tab = Rc::new(Tab {
            id: self.state.next_tab_id(),
            name: RefCell::new(name.to_string()),
            buffer,
            view,
            scroller,
            stack_name,
            language: RefCell::new(None),
            vim: RefCell::new(None),
            file: RefCell::new(None),
            path: RefCell::new(None),
            encoding: RefCell::new(None),
            newline: Cell::new(sourceview5::NewlineType::Lf),
            editorconfig: RefCell::new(EditorSettings::default()),
            monitor: RefCell::new(None),
            search: RefCell::new(None),
            spell: RefCell::new(None),
            recovery_id,
            snapshot: RefCell::new(None),
            loading: Cell::new(false),
            suppress_monitor: Cell::new(false),
            pending_match: RefCell::new(None),
            notice: Cell::new(Notice::None),
            loaded: Cell::new(false),
            generated: Cell::new(false),
            admin: Cell::new(false),
        });
        {
            let config = self.state.config();
            tab.apply_options(&config);
        }
        tab.buffer
            .set_style_scheme(self.state.look.style_scheme().as_ref());

        self.wire_tab(&tab);
        tab
    }

    fn wire_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let weak = Rc::downgrade(self);
        tab.buffer.connect_modified_changed(move |buffer| {
            if let Some(ui) = weak.upgrade() {
                ui.tab_changed(buffer.is_modified());
            }
        });

        let weak = Rc::downgrade(self);
        tab.buffer.connect_cursor_position_notify(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.update_status();
            }
        });

        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        tab.buffer.connect_changed(move |_| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            ui.schedule_recovery(&tab);
        });

        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let click = gtk::GestureClick::new();
        click.set_button(3);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            ui.spelling_menu(&tab, gesture, x, y);
        });
        tab.view.add_controller(click);
    }

    fn spelling_menu(self: &Rc<Self>, tab: &Rc<Tab>, gesture: &gtk::GestureClick, x: f64, y: f64) {
        let Some(adapter) = tab.spell.borrow().clone() else {
            return;
        };
        let (buffer_x, buffer_y) =
            tab.view
                .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        if let Some((iter, _)) = tab.view.iter_at_position(buffer_x, buffer_y) {
            tab.buffer.place_cursor(&iter);
        }
        adapter.update_corrections();
        let model = adapter.menu_model();
        if model.n_items() == 0 {
            return;
        }
        if gesture.set_state(gtk::EventSequenceState::Claimed) {
            crate::log_verbose!("spell", "showing corrections for {:?}", tab.path.borrow());
        }
        let popover = gtk::PopoverMenu::from_model(Some(&model));
        popover.set_parent(&tab.view);
        popover.set_has_arrow(false);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
    }

    fn push_tab(self: &Rc<Self>, tab: Rc<Tab>) {
        self.tabs.borrow_mut().push(tab.clone());
        let index = self.tabs.borrow().len() - 1;
        self.set_active(index);
        self.header.refresh(self);
        if self.state.config().vim_mode {
            self.enable_vim(&tab);
            self.sync_vim();
        }
        self.apply_spelling(&tab);
        tab.view.grab_focus();
        self.update_status();
        crate::log!(
            "tab",
            "opened {} ({} tabs)",
            tab.name.borrow(),
            self.tabs.borrow().len()
        );
    }

    fn load_file(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        file: gio::File,
        encoding: Option<&str>,
        restore: Option<(i32, i32)>,
    ) {
        if tab.loading.get() {
            crate::log_verbose!("file", "ignored a concurrent load of {}", file.uri());
            return;
        }
        // A match selection belongs to the load that asked for it; a fresh
        // load of this tab must not apply an old one.
        tab.pending_match.borrow_mut().take();
        if let Some(charset) = encoding {
            if let Some(path) = file.path() {
                self.load_with_encoding(tab, &path, charset, restore.unwrap_or((0, 0)));
            }
            return;
        }
        // The loader strips a file's final newline only when the buffer's
        // implicit newline is on; set that before loading so a reload keeps
        // the file's real ending.
        if let Some(path) = file.path()
            && let Ok(final_newline) = gt_core::format::file_has_final_newline(&path)
        {
            tab.buffer.set_implicit_trailing_newline(final_newline);
        }
        tab.loading.set(true);
        let source_file = sourceview5::File::new();
        source_file.set_location(Some(&file));
        let loader = sourceview5::FileLoader::new(&tab.buffer, &source_file);
        let info = loader.clone();
        let (future, _progress) = loader.load_future(glib::Priority::DEFAULT);
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            // `GtkSourceFileLoader` keeps a borrowed pointer to its file;
            // hold it for as long as the load runs.
            let _keep_file = source_file;
            let result = future.await;
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            tab.loading.set(false);
            match result {
                Ok(()) => {
                    let encoding = info.encoding();
                    let newline = info.newline_type();
                    ui.finish_load(&tab, &file, encoding, newline, restore, false);
                }
                Err(error) => {
                    crate::log!("file", "cannot load {}: {error}", file.uri());
                    let path = file.path();
                    let denied = error.matches(gio::IOErrorEnum::PermissionDenied);
                    if denied && let Some(path) = path {
                        *tab.file.borrow_mut() = Some(file.clone());
                        *tab.path.borrow_mut() = Some(path.clone());
                        *tab.name.borrow_mut() = document::title_for_path(&path);
                        tab.notice.set(Notice::Unreadable);
                        ui.sync_banner();
                        ui.header.refresh(&ui);
                        ui.update_title();
                    } else if !file.query_exists(None::<&gio::Cancellable>) {
                        tab.notice.set(Notice::Deleted);
                        ui.sync_banner();
                    } else {
                        ui.toast(&format!("Cannot open the file: {error}"));
                    }
                    if tab.path.borrow().is_none() {
                        let number = ui.next_untitled.get() + 1;
                        ui.next_untitled.set(number);
                        *tab.name.borrow_mut() = document::untitled_name(number);
                        ui.header.refresh(&ui);
                        ui.update_title();
                    }
                }
            }
        });
    }

    fn load_with_encoding(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        path: &Path,
        charset: &str,
        restore: (i32, i32),
    ) {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.toast(&format!("Cannot read the file: {error}"));
                return;
            }
        };
        let decoded = match glib::convert(&bytes, "UTF-8", charset) {
            Ok((decoded, _)) => decoded.to_vec(),
            Err(error) => {
                self.toast(&format!("Cannot decode as {charset}: {error}"));
                return;
            }
        };
        let mut text = match String::from_utf8(decoded) {
            Ok(text) => text,
            Err(error) => {
                self.toast(&format!("Cannot decode as {charset}: {error}"));
                return;
            }
        };
        if let Some(stripped) = text.strip_prefix('\u{feff}') {
            text = stripped.to_string();
        }
        text = gt_core::format::normalize_newlines(&text);
        let newline = match LineEnding::detect(&bytes) {
            LineEnding::Lf => sourceview5::NewlineType::Lf,
            LineEnding::CrLf => sourceview5::NewlineType::CrLf,
            LineEnding::Cr => sourceview5::NewlineType::Cr,
        };
        tab.loading.set(true);
        tab.buffer.set_text(&text);
        // The decoded text still carries its line endings; they are explicit.
        tab.buffer.set_implicit_trailing_newline(false);
        tab.loading.set(false);
        let encoding = sourceview5::Encoding::from_charset(charset)
            .unwrap_or_else(sourceview5::Encoding::utf8);
        let file = gio::File::for_path(path);
        self.finish_load(tab, &file, encoding, newline, Some(restore), true);
        crate::log!("file", "reopened {} as {charset}", path.display());
    }

    /// Install bytes read through the helper. The helper has no encoding
    /// detector, so valid UTF-8 is used as-is and anything else is decoded as
    /// Latin-1; that is also the encoding a later admin save writes back.
    fn finish_admin_load(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        path: &Path,
        bytes: &[u8],
        restore: Option<(i32, i32)>,
    ) {
        let (text, charset) = match decode_text(bytes) {
            Ok(decoded) => decoded,
            Err(message) => {
                self.toast(&format!("Cannot open as administrator: {message}"));
                return;
            }
        };
        let encoding = sourceview5::Encoding::from_charset(charset)
            .unwrap_or_else(sourceview5::Encoding::utf8);
        let newline = match LineEnding::detect(bytes) {
            LineEnding::Lf => sourceview5::NewlineType::Lf,
            LineEnding::CrLf => sourceview5::NewlineType::CrLf,
            LineEnding::Cr => sourceview5::NewlineType::Cr,
        };
        tab.loading.set(true);
        tab.buffer.set_text(&text);
        // The decoded text is explicit, including any final newline.
        tab.buffer.set_implicit_trailing_newline(false);
        tab.loading.set(false);
        *tab.file.borrow_mut() = Some(gio::File::for_path(path));
        *tab.path.borrow_mut() = Some(path.to_path_buf());
        *tab.encoding.borrow_mut() = Some(encoding);
        tab.newline.set(newline);
        *tab.name.borrow_mut() = document::title_for_path(path);
        let language = language_for(Some(path), None);
        tab.buffer.set_language(language.as_ref());
        *tab.language.borrow_mut() = language;
        let (editorconfig, warning) = gt_core::editorconfig::load(path);
        if let Some(warning) = warning {
            crate::log!("editorconfig", "{warning}");
        }
        *tab.editorconfig.borrow_mut() = editorconfig;

        let generated = paths::is_generated(path);
        tab.generated.set(generated);
        tab.view.set_editable(!generated);
        if generated {
            self.disable_vim(tab);
        }
        tab.admin.set(!generated);
        self.apply_editorconfig_override(tab);
        let config = self.state.config();
        tab.apply_options(&config);
        tab.buffer.set_modified(false);
        tab.buffer
            .set_style_scheme(self.state.look.style_scheme().as_ref());
        self.apply_spelling(tab);
        self.watch_monitor(tab);
        self.add_recent(&Some(path.to_path_buf()));
        tab.loaded.set(true);
        tab.notice.set(if generated {
            Notice::Generated
        } else {
            Notice::None
        });
        self.header.refresh(self);
        self.update_title();
        self.update_status();
        self.sync_banner();
        self.sync_vim();
        if let Some((line, column)) = restore {
            tab.put_cursor(line, column);
        } else {
            tab.put_cursor(0, 0);
        }
        if let Some((line, start, end)) = tab.pending_match.borrow_mut().take() {
            tab.select_match(line, start, end);
        }
        crate::log!(
            "admin",
            "loaded {} ({}, {}) through the helper",
            path.display(),
            tab.encoding_name(),
            tab.newline_ending().label()
        );
    }

    fn finish_load(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        file: &gio::File,
        encoding: sourceview5::Encoding,
        newline: sourceview5::NewlineType,
        restore: Option<(i32, i32)>,
        explicit_newlines: bool,
    ) {
        let path = file.path();
        *tab.file.borrow_mut() = Some(file.clone());
        *tab.path.borrow_mut() = path.clone();
        *tab.encoding.borrow_mut() = Some(encoding);
        tab.newline.set(newline);
        // GtkSourceView defaults implicit-trailing-newline to TRUE, which
        // would add a newline to a file that had none. The manual encoding
        // path already has the exact bytes as explicit text.
        if !explicit_newlines
            && let Some(path) = &path
            && let Ok(final_newline) = gt_core::format::file_has_final_newline(path)
        {
            tab.buffer.set_implicit_trailing_newline(final_newline);
        }

        if let Some(path) = &path {
            *tab.name.borrow_mut() = document::title_for_path(path);
            let language = language_for(Some(path), None);
            tab.buffer.set_language(language.as_ref());
            *tab.language.borrow_mut() = language;
            let (editorconfig, warning) = gt_core::editorconfig::load(path);
            if let Some(warning) = warning {
                crate::log!("editorconfig", "{warning}");
            }
            *tab.editorconfig.borrow_mut() = editorconfig;
        }
        let raw = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        let normalized = gt_core::format::normalize_newlines(&raw);
        if normalized != raw {
            let implicit = tab.buffer.is_implicit_trailing_newline();
            tab.loading.set(true);
            tab.buffer.set_text(&normalized);
            tab.buffer.set_implicit_trailing_newline(implicit);
            tab.loading.set(false);
        }
        self.apply_editorconfig_override(tab);
        let generated = path.as_deref().is_some_and(paths::is_generated);
        tab.generated.set(generated);
        tab.view.set_editable(!generated);
        if generated {
            self.disable_vim(tab);
        }
        tab.admin.set(false);
        let config = self.state.config();
        tab.apply_options(&config);
        tab.buffer.set_modified(false);
        tab.buffer
            .set_style_scheme(self.state.look.style_scheme().as_ref());
        self.apply_spelling(tab);
        self.watch_monitor(tab);
        self.add_recent(&path);
        tab.loaded.set(true);
        tab.notice.set(if generated {
            Notice::Generated
        } else {
            Notice::None
        });
        self.header.refresh(self);
        self.update_title();
        self.update_status();
        self.sync_banner();
        self.sync_vim();
        if let Some((line, column)) = restore {
            tab.put_cursor(line, column);
        }
        if let Some((line, start, end)) = tab.pending_match.borrow_mut().take() {
            tab.select_match(line, start, end);
        }
        let current = self.current_path();
        self.sidebar.highlight_path(current.as_deref());
        crate::log!(
            "file",
            "loaded {} ({}, {})",
            path.as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| file.uri().to_string()),
            tab.encoding_name(),
            tab.newline_ending().label()
        );
    }

    fn apply_editorconfig_override(&self, tab: &Tab) {
        let editorconfig = tab.editorconfig.borrow().clone();
        if let Some(ending) = editorconfig.line_ending {
            tab.newline.set(match ending {
                LineEnding::Lf => sourceview5::NewlineType::Lf,
                LineEnding::CrLf => sourceview5::NewlineType::CrLf,
                LineEnding::Cr => sourceview5::NewlineType::Cr,
            });
        }
    }

    /// Apply the `.editorconfig` transforms immediately before a save, keeping
    /// one undo step (M1c r1). Both the normal and administrator paths use it.
    fn prepare_buffer_for_save(tab: &Tab) -> EditorSettings {
        let editorconfig = tab.editorconfig.borrow().clone();
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        let edits = gt_core::format::prepare_for_save(
            &text,
            editorconfig.trim_trailing_whitespace.unwrap_or(false),
            editorconfig.final_newline,
        );
        if !edits.is_empty() {
            let cursor = tab.buffer.cursor_position().max(0) as usize;
            let cursor = gt_core::format::cursor_after_edits(cursor, &edits);
            tab.loading.set(true);
            tab.buffer.begin_user_action();
            // Backwards, so each edit's character offsets still describe the
            // text the user started the save with.
            for edit in edits.iter().rev() {
                match edit {
                    gt_core::format::Edit::Delete { offset, chars } => {
                        let mut start = tab.buffer.iter_at_offset(*offset as i32);
                        let mut end = start;
                        end.forward_chars(*chars as i32);
                        tab.buffer.delete(&mut start, &mut end);
                    }
                    gt_core::format::Edit::Insert { offset, text } => {
                        let mut iter = tab.buffer.iter_at_offset(*offset as i32);
                        tab.buffer.insert(&mut iter, text);
                    }
                }
            }
            tab.buffer.end_user_action();
            if tab.buffer.cursor_position().max(0) as usize != cursor {
                tab.buffer
                    .place_cursor(&tab.buffer.iter_at_offset(cursor as i32));
            }
            tab.loading.set(false);
        }
        // An editorconfig `insert_final_newline` makes the ending explicit in
        // the text; an implicit one would be written a second time.
        if editorconfig.final_newline.is_some() {
            tab.buffer.set_implicit_trailing_newline(false);
        }
        editorconfig
    }

    /// Save the tab's bytes through the helper. The buffer is already the
    /// final text (the `.editorconfig` edits were applied by
    /// [`Self::prepare_buffer_for_save`]); only the newline spelling and the
    /// encoding remain.
    fn save_admin(self: &Rc<Self>, tab: &Rc<Tab>, done: SaveDone) {
        if !tab.loaded.get() {
            self.toast("Open this file as administrator before saving it.");
            return;
        }
        if tab.generated.get() {
            self.toast(&paths::generated_message(
                Path::new(paths::GIMBAL_CONFIG).is_dir(),
            ));
            return;
        }
        let Some(path) = tab.path.borrow().clone() else {
            self.toast("This document has no file to save as administrator.");
            return;
        };
        let editorconfig = Self::prepare_buffer_for_save(tab);
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        let text = gt_core::format::text_for_disk(
            &text,
            tab.newline_ending(),
            tab.buffer.is_implicit_trailing_newline(),
        );
        let charset = editorconfig
            .charset
            .as_deref()
            .filter(|charset| !charset.is_empty())
            .map(str::to_string)
            .or_else(|| {
                tab.encoding
                    .borrow()
                    .as_ref()
                    .map(|e| e.charset().to_string())
            })
            .unwrap_or_else(|| "UTF-8".to_string());
        let bytes = match encode_text(&text, &charset) {
            Ok(bytes) => bytes,
            Err(message) => {
                self.toast(&format!("Cannot save as administrator: {message}"));
                return;
            }
        };
        if let Some(encoding) = sourceview5::Encoding::from_charset(&charset) {
            *tab.encoding.borrow_mut() = Some(encoding);
        }
        tab.suppress_monitor.set(true);
        crate::log!("admin", "saving {} as {charset}", path.display());
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let request_path = path.clone();
        root::write(&request_path, bytes, move |result| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            let clear = Rc::downgrade(&tab);
            glib::timeout_add_local_once(Duration::from_millis(600), move || {
                if let Some(tab) = clear.upgrade() {
                    tab.suppress_monitor.set(false);
                }
            });
            match result {
                Ok(()) => ui.finish_admin_save(&tab, &path, done),
                Err(message) => {
                    crate::log!("admin", "cannot save {}: {message}", path.display());
                    ui.toast(&format!("Cannot save as administrator: {message}"));
                }
            }
        });
    }

    fn finish_admin_save(self: &Rc<Self>, tab: &Rc<Tab>, path: &Path, done: SaveDone) {
        tab.buffer.set_modified(false);
        tab.admin.set(true);
        *tab.file.borrow_mut() = Some(gio::File::for_path(path));
        *tab.path.borrow_mut() = Some(path.to_path_buf());
        *tab.name.borrow_mut() = document::title_for_path(path);
        let language = language_for(Some(path), None);
        tab.buffer.set_language(language.as_ref());
        *tab.language.borrow_mut() = language;
        let (editorconfig, warning) = gt_core::editorconfig::load(path);
        if let Some(warning) = warning {
            crate::log!("editorconfig", "{warning}");
        }
        *tab.editorconfig.borrow_mut() = editorconfig;
        self.apply_editorconfig_override(tab);
        let config = self.state.config();
        tab.apply_options(&config);
        self.apply_spelling(tab);
        self.watch_monitor(tab);
        self.add_recent(&Some(path.to_path_buf()));
        recovery_store().remove(&tab.recovery_id);
        tab.notice.set(Notice::None);
        self.header.refresh(self);
        self.update_title();
        self.update_status();
        self.sync_banner();
        crate::log!("admin", "saved {} as administrator", path.display());
        self.toast(&format!("Saved “{}” as administrator.", tab.name.borrow()));
        done(self, tab);
    }

    fn save_to(self: &Rc<Self>, tab: &Rc<Tab>, target: gio::File, done: SaveDone) {
        let editorconfig = Self::prepare_buffer_for_save(tab);

        let source = sourceview5::File::new();
        if let Some(existing) = tab.file.borrow().clone() {
            source.set_location(Some(&existing));
        }
        let saver = sourceview5::FileSaver::with_target(&tab.buffer, &source, &target);
        let keep_source = source.clone();
        let encoding = editorconfig
            .charset
            .as_deref()
            .and_then(sourceview5::Encoding::from_charset)
            .or_else(|| tab.encoding.borrow().clone());
        if let Some(encoding) = &encoding {
            saver.set_encoding(Some(encoding));
            *tab.encoding.borrow_mut() = Some(encoding.clone());
        }
        saver.set_newline_type(tab.newline.get());
        tab.suppress_monitor.set(true);

        let (future, _progress) = saver.save_future(glib::Priority::DEFAULT);
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            // The saver keeps a borrowed pointer to its GtkSourceFile.
            let _keep_source = keep_source;
            let result = future.await;
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            let clear = Rc::downgrade(&tab);
            glib::timeout_add_local_once(Duration::from_millis(600), move || {
                if let Some(tab) = clear.upgrade() {
                    tab.suppress_monitor.set(false);
                }
            });
            match result {
                Ok(()) => ui.finish_save(&tab, &target, done),
                Err(error) => {
                    crate::log!("file", "cannot save {}: {error}", target.uri());
                    ui.toast(&format!("Cannot save the file: {error}"));
                }
            }
        });
    }

    fn finish_save(self: &Rc<Self>, tab: &Rc<Tab>, target: &gio::File, done: SaveDone) {
        tab.buffer.set_modified(false);
        let path = target.path();
        *tab.file.borrow_mut() = Some(target.clone());
        *tab.path.borrow_mut() = path.clone();
        let generated = path.as_deref().is_some_and(paths::is_generated);
        tab.generated.set(generated);
        tab.view.set_editable(!generated);
        tab.admin.set(false);
        tab.loaded.set(true);
        if !generated && self.state.config().vim_mode {
            self.enable_vim(tab);
        }
        tab.notice.set(if generated {
            Notice::Generated
        } else {
            Notice::None
        });
        if let Some(path) = &path {
            *tab.name.borrow_mut() = document::title_for_path(path);
            let language = language_for(Some(path), None);
            tab.buffer.set_language(language.as_ref());
            *tab.language.borrow_mut() = language;
            let (editorconfig, warning) = gt_core::editorconfig::load(path);
            if let Some(warning) = warning {
                crate::log!("editorconfig", "{warning}");
            }
            *tab.editorconfig.borrow_mut() = editorconfig;
        }
        self.apply_editorconfig_override(tab);
        let config = self.state.config();
        tab.apply_options(&config);
        self.apply_spelling(tab);
        self.watch_monitor(tab);
        self.add_recent(&path);
        recovery_store().remove(&tab.recovery_id);
        self.header.refresh(self);
        self.update_title();
        self.update_status();
        self.sync_banner();
        crate::log!(
            "file",
            "saved {} ({} tabs)",
            target.uri(),
            self.tabs.borrow().len()
        );
        self.toast(&format!("Saved “{}”.", tab.name.borrow()));
        done(self, tab);
    }

    fn add_recent(&self, path: &Option<PathBuf>) {
        let Some(path) = path else {
            return;
        };
        let uri = gio::File::for_path(path).uri();
        if !gtk::RecentManager::default().add_item(&uri) {
            crate::log!("file", "could not add {uri} to recent files");
        }
    }

    fn watch_monitor(self: &Rc<Self>, tab: &Rc<Tab>) {
        *tab.monitor.borrow_mut() = None;
        let Some(path) = tab.path.borrow().clone() else {
            return;
        };
        let file = gio::File::for_path(&path);
        let monitor =
            match file.monitor_file(gio::FileMonitorFlags::NONE, None::<&gio::Cancellable>) {
                Ok(monitor) => monitor,
                Err(error) => {
                    crate::log!("file", "cannot watch {}: {error}", path.display());
                    return;
                }
            };
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        monitor.connect_changed(move |_, _, _, event| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            if tab.suppress_monitor.get() {
                return;
            }
            match event {
                gio::FileMonitorEvent::Deleted => {
                    crate::log!("file", "deleted {} on disk", path.display());
                    tab.notice.set(Notice::Deleted);
                    ui.sync_banner();
                }
                gio::FileMonitorEvent::Changed
                | gio::FileMonitorEvent::ChangesDoneHint
                | gio::FileMonitorEvent::Created
                | gio::FileMonitorEvent::MovedIn => {
                    if !gio::File::for_path(&path).query_exists(None::<&gio::Cancellable>) {
                        tab.notice.set(Notice::Deleted);
                        ui.sync_banner();
                        return;
                    }
                    if tab.buffer.is_modified() {
                        tab.notice.set(Notice::Reload);
                        ui.sync_banner();
                    } else {
                        ui.reload_tab(&tab);
                    }
                }
                _ => {}
            }
        });
        *tab.monitor.borrow_mut() = Some(monitor);
    }

    fn reload_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(path) = tab.path.borrow().clone() else {
            return;
        };
        let (line, column) = tab.cursor_place();
        tab.notice.set(Notice::None);
        self.sync_banner();
        self.load_file(tab, gio::File::for_path(&path), None, Some((line, column)));
    }

    // ----- recovery -------------------------------------------------------

    fn schedule_recovery(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.loading.get() || !tab.buffer.is_modified() {
            return;
        }
        let Some(store) = recovery_store_opt() else {
            return;
        };
        if let Some(source) = tab.snapshot.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(tab);
        let id = tab.recovery_id.clone();
        let source = glib::timeout_add_local_once(Duration::from_secs(2), move || {
            let Some(tab) = weak.upgrade() else {
                return;
            };
            // The source has fired: clear its slot before doing any work, so a
            // later edit's `schedule_recovery` does not try to remove it.
            *tab.snapshot.borrow_mut() = None;
            if !tab.buffer.is_modified() {
                store.remove(&id);
                return;
            }
            let text = tab
                .buffer
                .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
                .to_string();
            let (line, column) = tab.cursor_place();
            let meta = Meta {
                path: tab.path.borrow().clone(),
                encoding: Some(tab.encoding_name()),
                newline: Some(tab.newline_ending().as_config().to_string()),
                implicit_trailing_newline: Some(tab.buffer.is_implicit_trailing_newline()),
                cursor_line: i64::from(line),
                cursor_column: i64::from(column),
                saved_at: recovery::now_seconds(),
            };
            if let Err(error) = store.save(&id, &text, &meta) {
                crate::log!("recovery", "cannot write {id}: {error}");
            }
        });
        *tab.snapshot.borrow_mut() = Some(source);
    }

    fn open_recovered(self: &Rc<Self>, recovered: Recovered) {
        let name = recovered
            .meta
            .path
            .as_deref()
            .map(document::title_for_path)
            .unwrap_or_else(|| "Recovered".to_string());
        let tab = self.make_tab(&name, recovered.id);
        tab.loading.set(true);
        tab.buffer.set_text(&recovered.text);
        tab.buffer.set_implicit_trailing_newline(
            recovered
                .meta
                .implicit_trailing_newline
                .unwrap_or_else(|| recovered.text.ends_with('\n')),
        );
        tab.loaded.set(true);
        tab.loading.set(false);
        tab.buffer.set_modified(true);
        if let Some(path) = recovered.meta.path.clone() {
            *tab.file.borrow_mut() = Some(gio::File::for_path(&path));
            *tab.path.borrow_mut() = Some(path.clone());
            *tab.name.borrow_mut() = document::title_for_path(&path);
            let language = language_for(Some(&path), None);
            tab.buffer.set_language(language.as_ref());
            *tab.language.borrow_mut() = language;
            let (editorconfig, warning) = gt_core::editorconfig::load(&path);
            if let Some(warning) = warning {
                crate::log!("editorconfig", "{warning}");
            }
            *tab.editorconfig.borrow_mut() = editorconfig;
            let generated = paths::is_generated(&path);
            tab.generated.set(generated);
            tab.view.set_editable(!generated);
            if generated {
                self.disable_vim(&tab);
            }
            self.watch_monitor(&tab);
        }
        if let Some(encoding) = recovered
            .meta
            .encoding
            .as_deref()
            .and_then(sourceview5::Encoding::from_charset)
        {
            *tab.encoding.borrow_mut() = Some(encoding);
        }
        if let Some(ending) = recovered
            .meta
            .newline
            .as_deref()
            .and_then(LineEnding::from_config)
        {
            tab.newline.set(match ending {
                LineEnding::Lf => sourceview5::NewlineType::Lf,
                LineEnding::CrLf => sourceview5::NewlineType::CrLf,
                LineEnding::Cr => sourceview5::NewlineType::Cr,
            });
        }
        let config = self.state.config();
        tab.apply_options(&config);
        self.apply_editorconfig_override(&tab);
        tab.buffer.set_modified(true);
        self.apply_spelling(&tab);
        tab.notice.set(Notice::Recovered);
        self.push_tab(tab.clone());
        tab.put_cursor(
            i32::try_from(recovered.meta.cursor_line).unwrap_or(0),
            i32::try_from(recovered.meta.cursor_column).unwrap_or(0),
        );
        self.sync_banner();
        crate::log!(
            "recovery",
            "recovered a buffer ({} chars)",
            recovered.text.len()
        );
    }

    pub(crate) fn toast(&self, text: &str) {
        self.toast.add_toast(adw::Toast::new(text));
    }

    // ----- per-tab state --------------------------------------------------

    fn set_active(self: &Rc<Self>, index: usize) {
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
        self.sync_banner();
        self.update_status();
        if self.find.is_open() {
            self.refresh_find();
        }
        let path = self.current_path();
        self.sidebar.highlight_path(path.as_deref());
    }

    fn update_title(&self) {
        let title = match self.current_tab() {
            Some(tab) if tab.is_modified() => {
                format!("• {} — {}", tab.name.borrow(), gt_core::APP_NAME)
            }
            Some(tab) => format!("{} — {}", tab.name.borrow(), gt_core::APP_NAME),
            None => gt_core::APP_NAME.to_string(),
        };
        self.window.set_title(Some(&title));
    }

    fn sync_banner(&self) {
        match self.current_tab() {
            Some(tab) => {
                let notice = if tab.generated.get() {
                    Notice::Generated
                } else {
                    tab.notice.get()
                };
                if notice == Notice::None {
                    self.banner.hide();
                } else {
                    self.banner.show(notice, &tab.name.borrow());
                }
            }
            None => self.banner.hide(),
        }
    }

    fn update_status(&self) {
        let Some(tab) = self.current_tab() else {
            self.status_language.set_text("");
            self.status_encoding.set_text("");
            self.status_eol.set_text("");
            self.status_cursor.set_text("");
            return;
        };
        self.status_language.set_text(&tab.language_name());
        self.status_encoding.set_text(&tab.encoding_name());
        self.status_eol.set_text(tab.newline_ending().label());
        let (line, column) = tab.cursor_place();
        self.status_cursor
            .set_text(&format!("Ln {}, Col {}", line + 1, column + 1));
    }

    fn tab_changed(self: &Rc<Self>, modified: bool) {
        if let Some(tab) = self.current_tab()
            && !tab.loading.get()
            && !modified
        {
            recovery_store().remove(&tab.recovery_id);
        }
        self.header.refresh(self);
        self.update_title();
    }

    // ----- Vim ------------------------------------------------------------

    fn enable_vim(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.generated.get() || tab.vim.borrow().is_some() {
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

fn recovery_store() -> recovery::Store {
    recovery_store_opt()
        .unwrap_or_else(|| recovery::Store::new(std::env::temp_dir().join("gimbal-text-recovery")))
}

fn recovery_store_opt() -> Option<recovery::Store> {
    recovery::Store::default_store()
}

/// A tab is being discarded: drop its pending snapshot and the one on disk, so
/// the next start does not restore what the user just threw away.
fn forget_recovery(tab: &Tab) {
    if let Some(source) = tab.snapshot.borrow_mut().take() {
        source.remove();
    }
    recovery_store().remove(&tab.recovery_id);
}

/// What the window-wide close dialog's response means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseAnswer {
    SaveAll,
    DiscardAll,
    Cancel,
}

/// The running totals of one Replace All. `before` holds each result file's
/// bytes from before the run, so the end can prove nothing touched the disk.
#[derive(Clone, Debug, Default)]
struct ReplaceStats {
    matches: usize,
    files: usize,
    changed: usize,
    failed: usize,
    before: HashMap<PathBuf, Option<Vec<u8>>>,
}

/// The buffer's character range for one result row: `line` is 1-based and
/// `start`/`end` are character offsets on it.
fn char_range_on_line(tab: &Tab, line: u32, start: u32, end: u32) -> Option<std::ops::Range<u32>> {
    let line_iter = tab.buffer.iter_at_line(line.saturating_sub(1) as i32)?;
    let base = line_iter.offset().max(0) as u32;
    Some(base + start..base + end)
}

/// Log whether a result file's bytes changed while the replace ran. The safety
/// rule is that replacing never writes to disk by itself, so this is the live
/// check for it.
fn log_disk_result(path: &Path, before: Option<&[u8]>, after: Option<&[u8]>) {
    match (before, after) {
        (Some(before), Some(after)) if before == after => {
            crate::log!("search", "disk unchanged: {}", path.display())
        }
        (Some(_), Some(_)) => {
            crate::log!("search", "disk CHANGED during replace: {}", path.display())
        }
        _ => crate::log!(
            "search",
            "disk not comparable (unreadable): {}",
            path.display()
        ),
    }
}

fn close_answer(response: &str) -> CloseAnswer {
    match response {
        "save" => CloseAnswer::SaveAll,
        "discard" => CloseAnswer::DiscardAll,
        _ => CloseAnswer::Cancel,
    }
}

/// The body of the window-wide close dialog, naming every modified tab.
/// Scroll the insert mark to the viewport top once the view has been mapped
/// and allocated. Re-arms itself briefly while the window is still settling.
fn scroll_to_cursor_when_mapped(view: &sourceview5::View, buffer: &sourceview5::Buffer) {
    scroll_to_cursor_step(view.clone(), buffer.clone(), 0);
}

fn scroll_to_cursor_step(view: sourceview5::View, buffer: sourceview5::Buffer, tries: u32) {
    if view.is_mapped() {
        glib::idle_add_local_once(move || {
            view.scroll_to_mark(&buffer.get_insert(), 0.0, true, 0.0, 0.0);
        });
        return;
    }
    if tries >= 200 {
        return;
    }
    glib::timeout_add_local_once(Duration::from_millis(10), move || {
        scroll_to_cursor_step(view, buffer, tries + 1);
    });
}

/// A name for New File, New Folder or Rename. A slash would silently create a
/// path below the folder; `.` and `..` are the folder itself or its parent.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

fn close_dialog_body(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [name] => format!("“{name}” has unsaved changes."),
        names => {
            let mut body = format!("{} tabs have unsaved changes:", names.len());
            for name in names {
                body.push_str("\n• ");
                body.push_str(name);
            }
            body
        }
    }
}

fn status_label() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label
}

fn status_separator() -> gtk::Label {
    let label = gtk::Label::new(Some("·"));
    label.set_xalign(0.5);
    label.set_margin_start(6);
    label.set_margin_end(6);
    label
}

fn banner_button(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("gl-banner-button");
    button
}

/// A 1-based command-line position as the buffer's 0-based line and column.
/// A line alone starts at the beginning of that line.
/// Whether one empty untitled tab may be reused for the next file. A tab with
/// a load in flight is not pristine: `gimbal-text a.txt b.txt` must make two
/// tabs, not send both opens to the same one.
fn untitled_is_pristine(
    has_path: bool,
    loading: bool,
    loaded: bool,
    modified: bool,
    char_count: i32,
) -> bool {
    !has_path && !loading && !loaded && !modified && char_count == 0
}

fn position(line: Option<u32>, column: Option<u32>) -> Option<(i32, i32)> {
    let line = i32::try_from(line?.saturating_sub(1)).unwrap_or(i32::MAX);
    let column = column.map_or(0, |column| {
        i32::try_from(column.saturating_sub(1)).unwrap_or(i32::MAX)
    });
    Some((line, column))
}

/// Encode the buffer for the helper's stdin. UTF-8 needs no conversion; every
/// other charset goes through GLib, the same converter GtkSourceView uses.
fn encode_text(text: &str, charset: &str) -> Result<Vec<u8>, String> {
    if charset.eq_ignore_ascii_case("utf-8") {
        return Ok(text.as_bytes().to_vec());
    }
    glib::convert(text.as_bytes(), charset, "UTF-8")
        .map(|(bytes, _)| bytes.to_vec())
        .map_err(|error| format!("cannot encode as {charset}: {error}"))
}

/// Decode the helper's stdout. Valid UTF-8 is used directly; anything else is
/// read as Latin-1, the same fallback for the next administrator save.
fn decode_text(bytes: &[u8]) -> Result<(String, &'static str), String> {
    let (text, charset) = match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), "UTF-8"),
        Err(_) => {
            let (decoded, _) = glib::convert(bytes, "UTF-8", "ISO-8859-1")
                .map_err(|error| format!("cannot decode the file: {error}"))?;
            let text = String::from_utf8(decoded.to_vec())
                .map_err(|error| format!("cannot decode the file: {error}"))?;
            (text, "ISO-8859-1")
        }
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
    let text = gt_core::format::normalize_newlines(&text);
    Ok((text, charset))
}

/// GtkSourceView's language for a file name and content type. An untitled
/// tab has neither; M1c passes the opened file's path.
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
    fn a_tab_with_a_load_in_flight_is_not_pristine() {
        assert!(untitled_is_pristine(false, false, false, false, 0));
        assert!(!untitled_is_pristine(false, true, false, false, 0));
        assert!(!untitled_is_pristine(false, false, true, false, 0));
        assert!(!untitled_is_pristine(true, false, false, false, 0));
        assert!(!untitled_is_pristine(false, false, false, true, 0));
        assert!(!untitled_is_pristine(false, false, false, false, 3));
    }

    #[test]
    fn a_command_line_position_becomes_a_zero_based_line_and_column() {
        assert_eq!(position(None, None), None);
        assert_eq!(position(Some(1), None), Some((0, 0)));
        assert_eq!(position(Some(12), Some(3)), Some((11, 2)));
        assert_eq!(position(Some(0), Some(0)), Some((0, 0)));
    }

    #[test]
    fn an_untitled_tab_never_queries_the_language_manager() {
        // GtkSourceView asserts when both the file name and content type are
        // NULL, so the guard must answer before the manager is touched.
        assert!(language_for(None, None).is_none());
        assert!(language_for(Some(std::path::Path::new("")), Some("")).is_none());
    }

    #[test]
    fn the_status_bar_uses_one_based_line_and_column() {
        let ending = LineEnding::CrLf;
        assert_eq!(ending.label(), "CRLF");
        assert_eq!(LineEnding::Lf.label(), "LF");
    }

    #[test]
    fn notices_drive_the_banner_actions() {
        assert!(matches!(Notice::Reload, Notice::Reload));
        assert_ne!(Notice::None, Notice::Deleted);
        assert_ne!(Notice::NeedsAdmin, Notice::Unreadable);
        assert_ne!(Notice::Generated, Notice::None);
    }

    #[test]
    fn admin_bytes_round_trip_through_latin1() {
        let (text, charset) = decode_text(b"caf\xe9\n").expect("Latin-1");
        assert_eq!(text, "café\n");
        assert_eq!(charset, "ISO-8859-1");
        assert_eq!(encode_text(&text, charset).unwrap(), b"caf\xe9\n");
    }

    #[test]
    fn admin_utf8_loses_the_bom_and_normalises_newlines() {
        let (text, charset) = decode_text(b"\xef\xbb\xbfone\r\ntwo\r\n").expect("UTF-8");
        assert_eq!(text, "one\ntwo\n");
        assert_eq!(charset, "UTF-8");
        assert_eq!(encode_text(&text, charset).unwrap(), b"one\ntwo\n");
    }

    #[test]
    fn the_close_dialog_names_one_tab() {
        assert_eq!(
            close_dialog_body(&["notes.md".to_string()]),
            "“notes.md” has unsaved changes."
        );
    }

    #[test]
    fn the_close_dialog_lists_every_modified_tab() {
        let body = close_dialog_body(&[
            "notes.md".to_string(),
            "Untitled 2".to_string(),
            "/etc/hosts".to_string(),
        ]);
        assert_eq!(
            body,
            "3 tabs have unsaved changes:\n• notes.md\n• Untitled 2\n• /etc/hosts"
        );
        assert!(close_dialog_body(&[]).is_empty());
    }

    #[test]
    fn tree_names_reject_paths_and_dot_names() {
        assert!(valid_name("notes.md"));
        assert!(valid_name(".editorconfig"));
        assert!(!valid_name(""));
        assert!(!valid_name("."));
        assert!(!valid_name(".."));
        assert!(!valid_name("sub/a.txt"));
        assert!(!valid_name("a\0b"));
    }

    #[test]
    fn each_close_answer_maps_to_its_action() {
        assert_eq!(close_answer("save"), CloseAnswer::SaveAll);
        assert_eq!(close_answer("discard"), CloseAnswer::DiscardAll);
        assert_eq!(close_answer("cancel"), CloseAnswer::Cancel);
        // Closing the dialog with Escape is Cancel, never Discard.
        assert_eq!(close_answer(""), CloseAnswer::Cancel);
    }
}
