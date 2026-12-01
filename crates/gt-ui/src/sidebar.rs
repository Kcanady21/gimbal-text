// SPDX-License-Identifier: GPL-3.0-or-later
//! The project sidebar: Gimbal Files' bordered panel, a lazy tree of the
//! project folder, and the commands its rows offer.
//!
//! The panel frame and collapse arithmetic follow Gimbal Files' left sidebar
//! (`frame.rs`, `layout.rs`); the tree itself is a virtualised
//! `gtk::ListView` over a `gtk::TreeListModel`, so a folder with thousands of
//! entries only builds the visible rows.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib, pango};

use crate::look::tokens::{GAP_M, GAP_S, scaled};
use crate::sidebar_layout;
use crate::window::EditorWindow;
use gt_core::command::{Caller, Invocation};
use gt_core::ignored::Ignorer;
use gt_core::project::{self, compare_entries};

const ATTRIBUTES: &str =
    "standard::name,standard::display-name,standard::type,standard::content-type";

/// One row's data. Kept small: the tree model owns one per entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub icon: String,
    pub ignored: bool,
}

/// The mutable per-row state the setup-time controllers share with bind.
struct RowSlots {
    entry: Rc<RefCell<Option<Entry>>>,
    row: Rc<RefCell<Option<gtk::TreeListRow>>>,
    expanded: Rc<RefCell<Option<glib::SignalHandlerId>>>,
    widget: gtk::Box,
}

/// One mutation the folder merge makes. Unchanged rows produce no step, so an
/// unchanged folder is empty.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MergeStep {
    Remove {
        path: PathBuf,
    },
    Insert {
        entry: Entry,
    },
    /// The same row object, with new data: rebind it in place.
    Rebind {
        entry: Entry,
    },
    /// A changed row that must be replaced by a new object.
    Replace {
        path: PathBuf,
        entry: Entry,
    },
}

pub struct Sidebar {
    host: gtk::Overlay,
    clip: gtk::ScrolledWindow,
    outline: gtk::Box,
    root: gtk::Box,
    toggle: gtk::Button,
    title: gtk::Label,
    pages: gtk::Stack,
    empty: gtk::Box,
    list: gtk::ListView,
    selection: gtk::SingleSelection,
    tree_model: gtk::TreeListModel,
    root_store: gio::ListStore,
    stores: RefCell<HashMap<PathBuf, gio::ListStore>>,
    generations: RefCell<HashMap<PathBuf, u64>>,
    monitors: RefCell<HashMap<PathBuf, gio::FileMonitor>>,
    /// Folders whose rows are expanded now. A refresh reloads only these and
    /// the root, never every store ever created.
    expanded: RefCell<HashSet<PathBuf>>,
    /// Folders whose first read was just started by `child_store`; the first
    /// expand must not start a second read.
    fresh: RefCell<HashSet<PathBuf>>,
    slots: RefCell<HashMap<usize, RowSlots>>,
    project: RefCell<Option<PathBuf>>,
    ignorer: RefCell<Option<Rc<Ignorer>>>,
    show_ignored: Cell<bool>,
    scale: Cell<f64>,
    next_generation: Cell<u64>,
    ui: RefCell<Weak<EditorWindow>>,
}

impl Sidebar {
    pub fn new() -> Rc<Self> {
        let host = gtk::Overlay::new();
        let clip = gtk::ScrolledWindow::new();
        clip.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        clip.set_propagate_natural_width(false);
        clip.set_vexpand(true);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("gl-panel");
        root.set_vexpand(true);

        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let title_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        title_slot.add_css_class("gl-icon-slot");
        let title = gtk::Label::new(None);
        title.add_css_class("gl-title");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title_row.append(&title);
        title_row.append(&title_slot);
        root.append(&title_row);

        let rule = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rule.add_css_class("gl-rule");
        root.append(&rule);

        let pages = gtk::Stack::new();
        pages.set_vexpand(true);
        pages.set_transition_type(gtk::StackTransitionType::Crossfade);
        pages.set_transition_duration(crate::look::motion::ms(120));
        root.append(&pages);

        let empty = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.add_css_class("gl-tree-empty");
        let empty_label = gtk::Label::new(Some("No folder open"));
        empty_label.set_xalign(0.0);
        empty.append(&empty_label);
        let open = gtk::Button::with_label("Open Folder…");
        open.add_css_class("gl-sidebar-open");
        open.set_halign(gtk::Align::Start);
        empty.append(&open);
        pages.add_named(&empty, Some("empty"));

        let tree_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        tree_page.add_css_class("gl-tree");
        tree_page.set_vexpand(true);
        let tree_scroller = gtk::ScrolledWindow::new();
        tree_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        tree_scroller.set_vexpand(true);

        let root_store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let sidebar_slot: Rc<RefCell<Weak<Self>>> = Rc::new(RefCell::new(Weak::new()));
        let create_slot = sidebar_slot.clone();
        let tree_model = gtk::TreeListModel::new(root_store.clone(), false, false, move |object| {
            let entry = entry_of(object)?;
            if !entry.is_dir {
                return None;
            }
            let sidebar = create_slot.borrow().upgrade()?;
            Some(sidebar.child_store(&entry.path).upcast())
        });

        let selection = gtk::SingleSelection::new(Some(tree_model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::ListItemFactory>);
        list.set_single_click_activate(false);
        list.set_vexpand(true);
        list.add_css_class("gl-tree-list");
        tree_scroller.set_child(Some(&list));
        tree_page.append(&tree_scroller);
        pages.add_named(&tree_page, Some("tree"));

        let outline = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        outline.add_css_class("gl-panel-outline");
        outline.set_hexpand(true);
        outline.set_vexpand(true);
        outline.set_halign(gtk::Align::Fill);
        outline.set_valign(gtk::Align::Fill);
        outline.set_can_target(false);
        outline.set_visible(false);

        let toggle = gtk::Button::new();
        toggle.set_child(Some(&gtk::Image::from_icon_name("sidebar-show-symbolic")));
        toggle.add_css_class("gl-icon-button");
        toggle.set_tooltip_text(Some("Show/Hide Sidebar"));
        toggle.update_property(&[gtk::accessible::Property::Label("Show or hide the sidebar")]);
        toggle.set_valign(gtk::Align::Start);
        toggle.set_halign(gtk::Align::End);

        clip.set_child(Some(&root));
        host.set_child(Some(&clip));
        host.add_overlay(&outline);
        host.add_overlay(&toggle);

        let sidebar = Rc::new(Self {
            host,
            clip,
            outline,
            root,
            toggle,
            title,
            pages,
            empty,
            list,
            selection,
            tree_model,
            root_store,
            stores: RefCell::new(HashMap::new()),
            generations: RefCell::new(HashMap::new()),
            monitors: RefCell::new(HashMap::new()),
            expanded: RefCell::new(HashSet::new()),
            fresh: RefCell::new(HashSet::new()),
            slots: RefCell::new(HashMap::new()),
            project: RefCell::new(None),
            ignorer: RefCell::new(None),
            show_ignored: Cell::new(false),
            scale: Cell::new(1.0),
            next_generation: Cell::new(0),
            ui: RefCell::new(Weak::new()),
        });
        *sidebar_slot.borrow_mut() = Rc::downgrade(&sidebar);
        sidebar.build_factory();
        sidebar.wire_buttons(&open);
        sidebar
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.host
    }

    pub fn wire(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        let weak = Rc::downgrade(self);
        self.toggle.connect_clicked(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && let Some(ui) = sidebar.ui.borrow().upgrade()
            {
                ui.state()
                    .dispatch(Caller::Ui, Invocation::new("view.sidebar"));
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_activate(move |_, position| {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.activate(position);
            }
        });
        self.install_keys();
    }

    fn wire_buttons(self: &Rc<Self>, open: &gtk::Button) {
        let weak = Rc::downgrade(self);
        open.connect_clicked(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && let Some(ui) = sidebar.ui.borrow().upgrade()
            {
                ui.state()
                    .dispatch(Caller::Ui, Invocation::new("project.open-dialog"));
            }
        });
    }

    pub fn set_scale(self: &Rc<Self>, scale: f64) {
        self.scale.set(scale);
        let inset = sidebar_layout::inset(scale);
        self.host.set_margin_start(inset);
        self.host.set_margin_bottom(inset);
        self.toggle
            .set_margin_top(sidebar_layout::panel_button_inset(scale));
        self.toggle
            .set_margin_end(sidebar_layout::panel_button_inset(scale));
        self.host
            .set_width_request(sidebar_layout::strip_width(scale));
        self.empty.set_margin_top(scaled(GAP_M, scale));
        self.root
            .set_width_request(scaled(crate::look::tokens::SIDEBAR_MIN, scale));
    }

    /// Put `root` in the panel, or clear it. The project model has already
    /// canonicalised the path.
    pub fn set_project(self: &Rc<Self>, root: Option<PathBuf>, show_ignored: bool) {
        self.show_ignored.set(show_ignored);
        self.next_generation.set(self.next_generation.get() + 1);
        self.monitors.borrow_mut().clear();
        self.stores.borrow_mut().clear();
        self.generations.borrow_mut().clear();
        self.expanded.borrow_mut().clear();
        self.fresh.borrow_mut().clear();
        self.slots.borrow_mut().clear();
        self.root_store.remove_all();
        *self.project.borrow_mut() = root.clone();
        *self.ignorer.borrow_mut() = root
            .as_ref()
            .map(|path| Rc::new(Ignorer::for_project(path)));

        match root {
            Some(root) => {
                let name = project::Project::open(&root)
                    .map(|project| project.name())
                    .unwrap_or_else(|_| {
                        root.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| root.to_string_lossy().into_owned())
                    });
                self.title.set_text(&name);
                self.title.set_tooltip_text(Some(&root.to_string_lossy()));
                self.pages.set_visible_child_name("tree");
                self.stores
                    .borrow_mut()
                    .insert(root.clone(), self.root_store.clone());
                self.load_into(root.clone(), self.root_store.clone());
                self.monitor_dir(&root);
            }
            None => {
                self.title.set_text("");
                self.title.set_tooltip_text(None);
                self.pages.set_visible_child_name("empty");
            }
        }
    }

    pub fn set_show_ignored(self: &Rc<Self>, show_ignored: bool) {
        if self.show_ignored.replace(show_ignored) == show_ignored {
            return;
        }
        self.refresh();
    }

    /// Reload the root and the folders that are expanded now. A collapsed
    /// folder's store can stay around without costing a re-read.
    pub fn refresh(self: &Rc<Self>) {
        self.next_generation.set(self.next_generation.get() + 1);
        let mut wanted = self.expanded.borrow().clone();
        if let Some(root) = self.project.borrow().clone() {
            wanted.insert(root);
        }
        let stores: Vec<(PathBuf, gio::ListStore)> = self
            .stores
            .borrow()
            .iter()
            .filter(|(path, _)| wanted.contains(*path))
            .map(|(path, store)| (path.clone(), store.clone()))
            .collect();
        for (path, store) in stores {
            self.load_into(path, store);
        }
    }

    pub fn refresh_dir(self: &Rc<Self>, directory: &Path) {
        if let Some(store) = self.stores.borrow().get(directory).cloned() {
            self.load_into(directory.to_path_buf(), store);
        }
    }

    /// Add or update one row without rebuilding the folder. The file monitor
    /// uses this so a created or renamed entry does not collapse the folder's
    /// expanded children.
    fn add_entry(self: &Rc<Self>, directory: &Path, path: &Path) {
        let Some(store) = self.stores.borrow().get(directory).cloned() else {
            return;
        };
        let ignorer = self.ignorer.borrow().clone();
        let show_ignored = self.show_ignored.get();
        let info = match gio::File::for_path(path).query_info(
            ATTRIBUTES,
            gio::FileQueryInfoFlags::NONE,
            None::<&gio::Cancellable>,
        ) {
            Ok(info) => info,
            Err(error) => {
                crate::log_verbose!("sidebar", "cannot read {}: {error}", path.display());
                return;
            }
        };
        let Some(entry) = entry_from_info(directory, &info, ignorer.as_deref(), show_ignored)
        else {
            // It may now match a .gitignore rule after all.
            self.remove_entry(directory, path);
            return;
        };
        if let Some(index) = store_position(&store, path) {
            self.update_row(&store, index, entry);
            return;
        }
        let index = insertion_index(&store, &entry);
        store.insert(index, &glib::BoxedAnyObject::new(entry));
        crate::log_verbose!("sidebar", "added {}", path.display());
    }

    fn remove_entry(&self, directory: &Path, path: &Path) {
        let Some(store) = self.stores.borrow().get(directory).cloned() else {
            return;
        };
        if let Some(index) = store_position(&store, path) {
            store.remove(index);
            self.forget_subtree(path);
            crate::log_verbose!("sidebar", "removed {}", path.display());
        }
    }

    /// Change one row. A change to the ignored flag (or any change that keeps
    /// the row's kind and icon) updates the existing object, so a folder stays
    /// expanded. A different kind or icon replaces it.
    fn update_row(&self, store: &gio::ListStore, index: u32, entry: Entry) {
        let Some(old) = store.item(index).and_then(|item| entry_of(&item)) else {
            return;
        };
        if old == entry {
            return;
        }
        let same_shape =
            old.name == entry.name && old.is_dir == entry.is_dir && old.icon == entry.icon;
        if same_shape {
            if let Some(object) = store
                .item(index)
                .and_then(|item| item.downcast::<glib::BoxedAnyObject>().ok())
            {
                *object.borrow_mut::<Entry>() = entry.clone();
            }
            self.rebind_bound_row(&entry);
            return;
        }
        if old.is_dir {
            self.forget_subtree(&entry.path);
        }
        store.remove(index);
        let index = insertion_index(store, &entry);
        store.insert(index, &glib::BoxedAnyObject::new(entry));
    }

    /// Show a same-shape change (the ignored flag) on the row that is bound
    /// now, without asking the model for a new row. `items_changed(pos, 1, 1)`
    /// makes `TreeListModel` destroy the node and its expanded children, so a
    /// folder would fold; updating the bound widgets keeps it open.
    fn rebind_bound_row(&self, entry: &Entry) {
        for slots in self.slots.borrow().values() {
            let matches = slots
                .entry
                .borrow()
                .as_ref()
                .is_some_and(|current| current.path == entry.path);
            if !matches {
                continue;
            }
            *slots.entry.borrow_mut() = Some(entry.clone());
            if entry.ignored {
                slots.widget.add_css_class("dim");
            } else {
                slots.widget.remove_css_class("dim");
            }
        }
    }

    /// Drop the stores and monitors for `path` and every folder below it. A
    /// row that leaves the tree takes its watches with it.
    fn forget_subtree(&self, path: &Path) {
        let keys: Vec<PathBuf> = {
            let stores = self.stores.borrow();
            stores
                .keys()
                .filter(|key| key.as_path() == path || key.starts_with(path))
                .cloned()
                .collect()
        };
        for key in keys {
            self.stores.borrow_mut().remove(&key);
            self.generations.borrow_mut().remove(&key);
            self.expanded.borrow_mut().remove(&key);
            self.fresh.borrow_mut().remove(&key);
            self.drop_monitor(&key);
        }
    }

    /// The panel's rest state: contents hidden in the strip, no outline, and
    /// the button at its expanded or strip inset.
    pub fn set_rest(self: &Rc<Self>, collapsed: bool) {
        self.root.remove_css_class("gl-anim");
        self.clip.set_visible(!collapsed);
        self.outline.set_visible(false);
        self.outline.set_opacity(1.0);
        if let Some(root) = self.project.borrow().clone() {
            if collapsed {
                self.drop_monitor(&root);
            } else {
                let already_watched = self.monitors.borrow().contains_key(&root);
                self.monitor_dir(&root);
                if !already_watched {
                    self.refresh_dir(&root);
                }
            }
        }
        let scale = self.scale.get();
        let progress = if collapsed { 1.0 } else { 0.0 };
        self.toggle
            .set_margin_end(sidebar_layout::button_inset(scale, progress));
        self.root.set_width_request(if collapsed {
            sidebar_layout::strip_width(scale)
        } else {
            scaled(crate::look::tokens::SIDEBAR_MIN, scale)
        });
    }

    /// One animation frame: the outline fades and the button glides while the
    /// window moves the paned edge.
    pub fn frame(self: &Rc<Self>, width: i32, expanded: i32) {
        self.root.add_css_class("gl-anim");
        self.clip.set_visible(true);
        self.outline.set_visible(true);
        self.root.set_width_request(expanded.max(1));
        let scale = self.scale.get();
        let progress = sidebar_layout::collapse_progress(width, expanded, scale);
        self.outline
            .set_opacity(sidebar_layout::outline_opacity(progress));
        self.toggle
            .set_margin_end(sidebar_layout::button_inset(scale, progress));
    }

    /// Select the tree row for `path` when it is already visible; never
    /// expands anything. `None` clears the selection.
    pub fn highlight_path(self: &Rc<Self>, path: Option<&Path>) {
        let position = path.and_then(|path| self.position_of(path));
        match position {
            Some(position) if self.selection.selected() != position => {
                self.selection.set_selected(position);
            }
            Some(_) => {}
            None if path.is_some() => {}
            None => self.selection.set_selected(gtk::INVALID_LIST_POSITION),
        }
    }

    /// Expand down to `path`, select it and scroll it into view. Loading each
    /// folder is asynchronous, so the walk retries until the next row appears.
    pub fn reveal_path(self: &Rc<Self>, path: &Path) {
        let Some(root) = self.project.borrow().clone() else {
            return;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            return;
        };
        let mut ancestors = Vec::new();
        let mut current = root.clone();
        let components: Vec<_> = relative.components().collect();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            current.push(component);
            ancestors.push(current.clone());
        }
        let target = path.to_path_buf();
        self.reveal_step(target, ancestors, 0, 0);
    }

    fn reveal_step(
        self: &Rc<Self>,
        target: PathBuf,
        ancestors: Vec<PathBuf>,
        index: usize,
        tries: u32,
    ) {
        if tries > 80 {
            crate::log!(
                "sidebar",
                "could not reveal {} after {} tries",
                target.display(),
                tries
            );
            return;
        }
        if index < ancestors.len() {
            let Some(row) = self.visible_row(&ancestors[index]) else {
                self.retry_reveal(target, ancestors, index, tries);
                return;
            };
            if !row.is_expanded() {
                row.set_expanded(true);
            }
            if index + 1 < ancestors.len() && self.visible_row(&ancestors[index + 1]).is_none() {
                self.retry_reveal(target, ancestors, index, tries);
                return;
            }
            self.reveal_step(target, ancestors, index + 1, tries);
            return;
        }
        if let Some(position) = self.position_of(&target) {
            self.selection.set_selected(position);
            self.list
                .scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
            crate::log!("sidebar", "revealed {}", target.display());
        } else {
            self.retry_reveal(target, ancestors, index, tries);
        }
    }

    fn retry_reveal(
        self: &Rc<Self>,
        target: PathBuf,
        ancestors: Vec<PathBuf>,
        index: usize,
        tries: u32,
    ) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(40), move || {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.reveal_step(target, ancestors, index, tries + 1);
            }
        });
    }

    pub fn focus(&self) {
        self.list.grab_focus();
    }

    pub fn toggle_path(self: &Rc<Self>, path: &Path) {
        if let Some(row) = self.visible_row(path) {
            row.set_expanded(!row.is_expanded());
        }
    }

    pub fn selected_entry(&self) -> Option<Entry> {
        let row = self
            .selection
            .selected_item()?
            .downcast::<gtk::TreeListRow>()
            .ok()?;
        entry_of(&row.item()?)
    }

    /// The path a tree menu's New File/New Folder should go into: the folder
    /// itself, or a file's parent.
    pub fn folder_for(entry: &Entry) -> PathBuf {
        if entry.is_dir {
            entry.path.clone()
        } else {
            entry
                .path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| entry.path.clone())
        }
    }

    fn build_factory(self: &Rc<Self>) {
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("gl-tree-row");
            let expander = gtk::Button::new();
            expander.add_css_class("gl-tree-expander");
            expander.set_child(Some(&gtk::Image::from_icon_name("pan-end-symbolic")));
            expander.set_valign(gtk::Align::Center);
            let icon = gtk::Image::from_icon_name("text-x-generic-symbolic");
            icon.set_margin_start(0);
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_margin_start(0);
            row.append(&expander);
            row.append(&icon);
            row.append(&label);
            list_item.set_child(Some(&row));
            list_item.set_activatable(true);
            list_item.set_selectable(true);

            let entry_slot: Rc<RefCell<Option<Entry>>> = Rc::new(RefCell::new(None));
            let row_slot: Rc<RefCell<Option<gtk::TreeListRow>>> = Rc::new(RefCell::new(None));
            let expanded_slot: Rc<RefCell<Option<glib::SignalHandlerId>>> =
                Rc::new(RefCell::new(None));
            sidebar.slots.borrow_mut().insert(
                row.as_ptr() as usize,
                RowSlots {
                    entry: entry_slot.clone(),
                    row: row_slot.clone(),
                    expanded: expanded_slot.clone(),
                    widget: row.clone(),
                },
            );

            let expander_slot = row_slot.clone();
            expander.connect_clicked(move |_| {
                if let Some(row) = expander_slot.borrow().as_ref() {
                    row.set_expanded(!row.is_expanded());
                }
            });
            let click = gtk::GestureClick::new();
            click.set_button(3);
            let weak = weak.clone();
            click.connect_pressed(move |gesture, _, _, _| {
                let (Some(sidebar), Some(entry)) = (weak.upgrade(), entry_slot.borrow().clone())
                else {
                    return;
                };
                if let Some(row) = row_slot.borrow().as_ref() {
                    sidebar.selection.set_selected(row.position());
                }
                let Some(widget) = gesture.widget() else {
                    return;
                };
                sidebar.context_menu(&entry, &widget);
            });
            row.add_controller(click);
        });

        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            let Some(row) = list_item
                .item()
                .and_then(|item| item.downcast::<gtk::TreeListRow>().ok())
            else {
                return;
            };
            let Some(entry) = row.item().and_then(|item| entry_of(&item)) else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            let Some(row_widget) = child.downcast_ref::<gtk::Box>() else {
                return;
            };
            let (entry_slot, row_slot, expanded_slot) = {
                let slots = sidebar.slots.borrow();
                let Some(slots) = slots.get(&(row_widget.as_ptr() as usize)) else {
                    return;
                };
                (
                    slots.entry.clone(),
                    slots.row.clone(),
                    slots.expanded.clone(),
                )
            };
            if let Some(handler) = expanded_slot.borrow_mut().take()
                && let Some(old_row) = row_slot.borrow().as_ref()
            {
                old_row.disconnect(handler);
            }
            *entry_slot.borrow_mut() = Some(entry.clone());
            *row_slot.borrow_mut() = Some(row.clone());

            let children = row_widget.observe_children();
            let mut child = children.item(0);
            let mut index = 0;
            let mut expander = None;
            let mut icon = None;
            let mut label = None;
            while let Some(widget) = child {
                match index {
                    0 => expander = widget.downcast::<gtk::Button>().ok(),
                    1 => icon = widget.downcast::<gtk::Image>().ok(),
                    2 => label = widget.downcast::<gtk::Label>().ok(),
                    _ => {}
                }
                index += 1;
                child = children.item(index);
            }
            if let Some(label) = &label {
                label.set_text(&entry.name);
                label.set_margin_start(scaled(GAP_S, sidebar.scale.get()));
            }
            if let Some(icon) = &icon {
                icon.set_icon_name(Some(&entry.icon));
                icon.set_margin_start(scaled(GAP_S / 2.0, sidebar.scale.get()));
            }
            if let Some(expander) = &expander {
                // A file keeps the expander's space so its icon lines up with
                // a folder's icon at the same depth.
                expander.set_visible(true);
                expander.set_opacity(if entry.is_dir { 1.0 } else { 0.0 });
                expander.set_can_target(entry.is_dir);
                expander.set_can_focus(entry.is_dir);
                if entry.is_dir {
                    expander.set_icon_name(if row.is_expanded() {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    });
                }
            }
            row_widget.set_margin_start(
                f64::from(row.depth()) as i32 * scaled(GAP_M, sidebar.scale.get()),
            );
            if entry.ignored {
                row_widget.add_css_class("dim");
            } else {
                row_widget.remove_css_class("dim");
            }

            let weak = weak.clone();
            let path = entry.path.clone();
            let expander = expander.clone();
            let handler = row.connect_expanded_notify(move |row| {
                let Some(sidebar) = weak.upgrade() else {
                    return;
                };
                if let Some(expander) = &expander {
                    expander.set_icon_name(if row.is_expanded() {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    });
                }
                if row.is_expanded() {
                    sidebar.expanded.borrow_mut().insert(path.clone());
                    sidebar.monitor_dir(&path);
                    // `child_store` already started the first read.
                    if !sidebar.fresh.borrow_mut().remove(&path) {
                        sidebar.refresh_dir(&path);
                    }
                } else {
                    sidebar.expanded.borrow_mut().remove(&path);
                    sidebar.drop_monitor(&path);
                }
            });
            *expanded_slot.borrow_mut() = Some(handler);

            if entry.is_dir {
                if row.is_expanded() {
                    sidebar.expanded.borrow_mut().insert(entry.path.clone());
                    sidebar.monitor_dir(&entry.path);
                } else {
                    sidebar.expanded.borrow_mut().remove(&entry.path);
                    sidebar.drop_monitor(&entry.path);
                }
            }
        });

        let weak = Rc::downgrade(self);
        factory.connect_unbind(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            let Some(row_widget) = list_item
                .child()
                .and_then(|child| child.downcast::<gtk::Box>().ok())
            else {
                return;
            };
            let slots = sidebar.slots.borrow();
            let Some(slots) = slots.get(&(row_widget.as_ptr() as usize)) else {
                return;
            };
            if let Some(handler) = slots.expanded.borrow_mut().take()
                && let Some(row) = slots.row.borrow().as_ref()
            {
                row.disconnect(handler);
            }
            *slots.entry.borrow_mut() = None;
            *slots.row.borrow_mut() = None;
        });

        let weak = Rc::downgrade(self);
        factory.connect_teardown(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            let Some(row_widget) = list_item
                .child()
                .and_then(|child| child.downcast::<gtk::Box>().ok())
            else {
                return;
            };
            sidebar
                .slots
                .borrow_mut()
                .remove(&(row_widget.as_ptr() as usize));
        });

        self.list.set_factory(Some(&factory));
    }

    fn install_keys(self: &Rc<Self>) {
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        key.connect_key_pressed(move |_, key, _, _| {
            let Some(sidebar) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let row = sidebar
                .selection
                .selected_item()
                .and_then(|item| item.downcast::<gtk::TreeListRow>().ok());
            match key {
                gtk::gdk::Key::Escape => {
                    if let Some(ui) = sidebar.ui.borrow().upgrade() {
                        ui.focus_editor();
                    }
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::F2 => {
                    sidebar.dispatch_selected("tree.rename");
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    if let Some(position) = sidebar.selection.selected_item().and_then(|item| {
                        item.downcast::<gtk::TreeListRow>()
                            .ok()
                            .map(|row| row.position())
                    }) {
                        sidebar.activate(position);
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::Delete => {
                    sidebar.dispatch_selected("tree.trash");
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Right => {
                    if let Some(row) = row
                        && row.is_expandable()
                    {
                        row.set_expanded(true);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
                gtk::gdk::Key::Left => {
                    if let Some(row) = row {
                        if row.is_expanded() {
                            row.set_expanded(false);
                            return glib::Propagation::Stop;
                        }
                        if let Some(parent) = row.parent() {
                            sidebar.selection.set_selected(parent.position());
                            return glib::Propagation::Stop;
                        }
                    }
                    glib::Propagation::Proceed
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.list.add_controller(key);
    }

    fn dispatch_selected(&self, command: &str) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.state().dispatch(
                Caller::Hotkey,
                Invocation::new(command).arg("path", entry.path.to_string_lossy().into_owned()),
            );
        }
    }

    fn activate(self: &Rc<Self>, position: u32) {
        let Some(row) = self.tree_model.row(position) else {
            return;
        };
        let Some(entry) = row.item().and_then(|item| entry_of(&item)) else {
            return;
        };
        if entry.is_dir {
            if let Some(ui) = self.ui.borrow().upgrade() {
                ui.state().dispatch(
                    Caller::Ui,
                    Invocation::new("tree.open")
                        .arg("path", entry.path.to_string_lossy().into_owned()),
                );
            }
            return;
        }
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.state().dispatch(
                Caller::Ui,
                Invocation::new("file.open-path")
                    .arg("path", entry.path.to_string_lossy().into_owned()),
            );
        }
    }

    fn context_menu(self: &Rc<Self>, entry: &Entry, anchor: &gtk::Widget) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let popover = gtk::Popover::new();
        popover.set_parent(anchor);
        popover.set_has_arrow(false);
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.add_css_class("gl-menu");

        let path = entry.path.to_string_lossy().into_owned();
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "Open",
            Invocation::new("tree.open").arg("path", path.clone()),
            None,
        ));
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "Open in New Window",
            Invocation::new("tree.open-new-window").arg("path", path.clone()),
            None,
        ));
        menu.append(&sidebar_rule());
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "Copy Path",
            Invocation::new("tree.copy-path").arg("path", path.clone()),
            None,
        ));
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "Show in Files",
            Invocation::new("tree.show-in-files").arg("path", path.clone()),
            None,
        ));
        menu.append(&sidebar_rule());
        let folder = Self::folder_for(entry).to_string_lossy().into_owned();
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "New File…",
            Invocation::new("tree.new-file").arg("path", folder.clone()),
            None,
        ));
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "New Folder…",
            Invocation::new("tree.new-folder").arg("path", folder),
            None,
        ));
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "Rename…",
            Invocation::new("tree.rename").arg("path", path.clone()),
            None,
        ));
        menu.append(&sidebar_menu_item(
            &ui,
            &popover,
            "Move to Trash",
            Invocation::new("tree.trash").arg("path", path),
            None,
        ));

        popover.set_child(Some(&menu));
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
    }

    fn child_store(self: &Rc<Self>, path: &Path) -> gio::ListStore {
        if let Some(store) = self.stores.borrow().get(path) {
            return store.clone();
        }
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        self.stores
            .borrow_mut()
            .insert(path.to_path_buf(), store.clone());
        self.fresh.borrow_mut().insert(path.to_path_buf());
        self.load_into(path.to_path_buf(), store.clone());
        store
    }

    fn load_into(self: &Rc<Self>, directory: PathBuf, store: gio::ListStore) {
        let generation = self.next_generation.get() + 1;
        self.next_generation.set(generation);
        self.generations
            .borrow_mut()
            .insert(directory.clone(), generation);
        let ignorer = self.ignorer.borrow().clone();
        let show_ignored = self.show_ignored.get();
        if let Some(ignorer) = &ignorer {
            // A `.gitignore` in this folder applies to its children; read it
            // again on every load so an edit is picked up.
            ignorer.invalidate(&directory);
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let entries = read_entries(&directory, ignorer.as_deref(), show_ignored).await;
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            if sidebar.generations.borrow().get(&directory).copied() != Some(generation) {
                return;
            }
            let old: Vec<Entry> = (0..store.n_items())
                .filter_map(|index| store.item(index).and_then(|item| entry_of(&item)))
                .collect();
            let steps = merge_steps(&old, &entries);
            sidebar.apply_merge(&store, steps);
            crate::log!(
                "sidebar",
                "read {} ({} entr{})",
                directory.display(),
                entries.len(),
                if entries.len() == 1 { "y" } else { "ies" }
            );
        });
    }

    /// Apply a folder merge without rebuilding rows that did not change. The
    /// kept objects mean `TreeListModel` keeps their rows, expanded state and
    /// children.
    fn apply_merge(&self, store: &gio::ListStore, steps: Vec<MergeStep>) {
        for step in &steps {
            let path = match step {
                MergeStep::Remove { path } | MergeStep::Replace { path, .. } => path,
                MergeStep::Insert { .. } | MergeStep::Rebind { .. } => continue,
            };
            if let Some(index) = store_position(store, path) {
                store.remove(index);
            }
            self.forget_subtree(path);
        }
        for step in steps {
            match step {
                MergeStep::Insert { entry } | MergeStep::Replace { entry, .. } => {
                    let index = insertion_index(store, &entry);
                    store.insert(index, &glib::BoxedAnyObject::new(entry));
                }
                MergeStep::Rebind { entry } => {
                    let Some(index) = store_position(store, &entry.path) else {
                        continue;
                    };
                    if let Some(object) = store
                        .item(index)
                        .and_then(|item| item.downcast::<glib::BoxedAnyObject>().ok())
                    {
                        *object.borrow_mut::<Entry>() = entry.clone();
                    }
                    self.rebind_bound_row(&entry);
                }
                MergeStep::Remove { .. } => {}
            }
        }
    }

    fn monitor_dir(self: &Rc<Self>, directory: &Path) {
        if self.monitors.borrow().contains_key(directory) {
            return;
        }
        let file = gio::File::for_path(directory);
        let monitor = match file.monitor_directory(
            gio::FileMonitorFlags::WATCH_MOVES,
            None::<&gio::Cancellable>,
        ) {
            Ok(monitor) => monitor,
            Err(error) => {
                crate::log!("sidebar", "cannot watch {}: {error}", directory.display());
                return;
            }
        };
        let weak = Rc::downgrade(self);
        let path = directory.to_path_buf();
        monitor.connect_changed(move |_, file, other_file, event| {
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            let file_path = file.path();
            let other_path = other_file.and_then(|file| file.path());
            let changed = [file_path.as_deref(), other_path.as_deref()]
                .into_iter()
                .flatten()
                .any(|path| path.file_name().is_some_and(|name| name == ".gitignore"));
            if changed && let Some(ignorer) = sidebar.ignorer.borrow().as_ref() {
                ignorer.invalidate(&path);
                sidebar.refresh();
                return;
            }
            match event {
                gio::FileMonitorEvent::Created | gio::FileMonitorEvent::MovedIn => {
                    if let Some(file_path) = &file_path {
                        sidebar.add_entry(&path, file_path);
                    }
                }
                gio::FileMonitorEvent::Deleted | gio::FileMonitorEvent::MovedOut => {
                    if let Some(file_path) = &file_path {
                        sidebar.remove_entry(&path, file_path);
                    }
                }
                gio::FileMonitorEvent::Renamed => {
                    if let Some(file_path) = &file_path {
                        sidebar.remove_entry(&path, file_path);
                    }
                    if let Some(other_path) = &other_path {
                        sidebar.add_entry(&path, other_path);
                    }
                }
                _ => {}
            }
        });
        self.monitors
            .borrow_mut()
            .insert(directory.to_path_buf(), monitor);
        crate::log_verbose!("sidebar", "watching {}", directory.display());
        self.log_watch_count();
    }

    fn drop_monitor(&self, directory: &Path) {
        if self.monitors.borrow_mut().remove(directory).is_some() {
            crate::log_verbose!("sidebar", "stopped watching {}", directory.display());
            self.log_watch_count();
        }
    }

    fn log_watch_count(&self) {
        let count = self.monitors.borrow().len();
        crate::log_verbose!("sidebar", "watching {count} folder(s)");
    }

    fn visible_row(self: &Rc<Self>, path: &Path) -> Option<gtk::TreeListRow> {
        let count = self.tree_model.n_items();
        for index in 0..count {
            let Some(row) = self.tree_model.row(index) else {
                continue;
            };
            let Some(entry) = row.item().and_then(|item| entry_of(&item)) else {
                continue;
            };
            if entry.path == path {
                return Some(row);
            }
        }
        None
    }

    fn position_of(self: &Rc<Self>, path: &Path) -> Option<u32> {
        let count = self.tree_model.n_items();
        for index in 0..count {
            let Some(row) = self.tree_model.row(index) else {
                continue;
            };
            let Some(entry) = row.item().and_then(|item| entry_of(&item)) else {
                continue;
            };
            if entry.path == path {
                return Some(index);
            }
        }
        None
    }
}

fn entry_of(object: &glib::Object) -> Option<Entry> {
    object
        .downcast_ref::<glib::BoxedAnyObject>()
        .and_then(|boxed| boxed.try_borrow::<Entry>().ok())
        .map(|entry| entry.clone())
}

/// What a folder reload must change. Rows present in both lists with the same
/// data produce no step; only an ignored-flag (or other same-shape) change is
/// rebound in place, and a kind or icon change is replaced.
fn merge_steps(old: &[Entry], new: &[Entry]) -> Vec<MergeStep> {
    let old_by_path: HashMap<&Path, &Entry> = old
        .iter()
        .map(|entry| (entry.path.as_path(), entry))
        .collect();
    let new_paths: HashSet<&Path> = new.iter().map(|entry| entry.path.as_path()).collect();
    let mut steps = Vec::new();
    for entry in old {
        if !new_paths.contains(entry.path.as_path()) {
            steps.push(MergeStep::Remove {
                path: entry.path.clone(),
            });
        }
    }
    for entry in new {
        let Some(old) = old_by_path.get(entry.path.as_path()) else {
            steps.push(MergeStep::Insert {
                entry: entry.clone(),
            });
            continue;
        };
        if *old == entry {
            continue;
        }
        let same_shape =
            old.name == entry.name && old.is_dir == entry.is_dir && old.icon == entry.icon;
        if same_shape {
            steps.push(MergeStep::Rebind {
                entry: entry.clone(),
            });
        } else {
            steps.push(MergeStep::Replace {
                path: entry.path.clone(),
                entry: entry.clone(),
            });
        }
    }
    steps
}

fn store_position(store: &gio::ListStore, path: &Path) -> Option<u32> {
    for index in 0..store.n_items() {
        let Some(entry) = store.item(index).and_then(|item| entry_of(&item)) else {
            continue;
        };
        if entry.path == path {
            return Some(index);
        }
    }
    None
}

fn insertion_index(store: &gio::ListStore, entry: &Entry) -> u32 {
    for index in 0..store.n_items() {
        let Some(existing) = store.item(index).and_then(|item| entry_of(&item)) else {
            continue;
        };
        if compare_entries(&entry.name, entry.is_dir, &existing.name, existing.is_dir).is_lt() {
            return index;
        }
    }
    store.n_items()
}

async fn read_entries(
    directory: &Path,
    ignorer: Option<&Ignorer>,
    show_ignored: bool,
) -> Vec<Entry> {
    let file = gio::File::for_path(directory);
    let enumerator = match file
        .enumerate_children_future(
            ATTRIBUTES,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
    {
        Ok(enumerator) => enumerator,
        Err(error) => {
            crate::log!("sidebar", "cannot read {}: {error}", directory.display());
            return Vec::new();
        }
    };
    let mut infos = Vec::new();
    loop {
        match enumerator
            .next_files_future(128, glib::Priority::DEFAULT)
            .await
        {
            Ok(batch) if batch.is_empty() => break,
            Ok(batch) => infos.extend(batch),
            Err(error) => {
                crate::log!(
                    "sidebar",
                    "cannot finish reading {}: {error}",
                    directory.display()
                );
                break;
            }
        }
    }
    let _ = enumerator.close_future(glib::Priority::DEFAULT).await;

    let mut entries: Vec<Entry> = infos
        .into_iter()
        .filter_map(|info| entry_from_info(directory, &info, ignorer, show_ignored))
        .collect();
    entries
        .sort_by(|left, right| compare_entries(&left.name, left.is_dir, &right.name, right.is_dir));
    entries
}

fn entry_from_info(
    directory: &Path,
    info: &gio::FileInfo,
    ignorer: Option<&Ignorer>,
    show_ignored: bool,
) -> Option<Entry> {
    let name = info.name().to_string_lossy().into_owned();
    let is_dir = info.file_type() == gio::FileType::Directory;
    let path = directory.join(&name);
    let ignored = ignorer.is_some_and(|ignorer| ignorer.is_ignored(&path, is_dir));
    if !show_ignored && ignored {
        return None;
    }
    let icon = if is_dir {
        "folder-symbolic".to_string()
    } else {
        symbolic_icon(info)
    };
    Some(Entry {
        name,
        path,
        is_dir,
        icon,
        ignored,
    })
}

fn symbolic_icon(info: &gio::FileInfo) -> String {
    let content_type = info.content_type().map(|value| value.to_string());
    let icon = content_type
        .as_deref()
        .map(gio::content_type_get_symbolic_icon)
        .unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic-symbolic").upcast());
    icon.downcast::<gio::ThemedIcon>()
        .ok()
        .and_then(|icon| icon.names().first().cloned())
        .map(|name| name.to_string())
        .unwrap_or_else(|| "text-x-generic-symbolic".to_string())
}

fn sidebar_menu_item(
    ui: &Rc<EditorWindow>,
    popover: &gtk::Popover,
    label: &str,
    invocation: Invocation,
    hint: Option<String>,
) -> gtk::Button {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.append(&gtk::Label::new(Some(label)));
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    row.append(&spacer);
    if let Some(hint) = hint {
        let hint = gtk::Label::new(Some(&hint));
        hint.add_css_class("gl-menu-accelerator");
        row.append(&hint);
    }
    let button = gtk::Button::new();
    button.add_css_class("gl-menu-item");
    button.set_child(Some(&row));
    button.set_hexpand(true);
    let state = ui.state().clone();
    let popover = popover.clone();
    button.connect_clicked(move |_| {
        popover.popdown();
        state.dispatch(Caller::Ui, invocation.clone());
    });
    button
}

fn sidebar_rule() -> gtk::Box {
    let rule = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    rule.add_css_class("gl-rule");
    rule
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, is_dir: bool, ignored: bool) -> Entry {
        Entry {
            name: Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: PathBuf::from(path),
            is_dir,
            icon: if is_dir {
                "folder-symbolic".to_string()
            } else {
                "text-x-generic-symbolic".to_string()
            },
            ignored,
        }
    }

    #[test]
    fn a_merge_keeps_an_unchanged_folder() {
        let old = [entry("/p/a", true, false), entry("/p/b", false, false)];
        assert_eq!(merge_steps(&old, &old), Vec::new());
    }

    #[test]
    fn a_merge_inserts_a_new_row_in_its_place() {
        let old = [entry("/p/a", true, false), entry("/p/c", false, false)];
        let new = [
            entry("/p/a", true, false),
            entry("/p/b", false, false),
            entry("/p/c", false, false),
        ];
        assert_eq!(
            merge_steps(&old, &new),
            [MergeStep::Insert {
                entry: entry("/p/b", false, false)
            }]
        );
    }

    #[test]
    fn a_merge_removes_a_gone_row() {
        let old = [entry("/p/a", true, false), entry("/p/b", false, false)];
        let new = [entry("/p/a", true, false)];
        assert_eq!(
            merge_steps(&old, &new),
            [MergeStep::Remove {
                path: PathBuf::from("/p/b")
            }]
        );
    }

    #[test]
    fn a_rename_is_a_remove_and_an_insert() {
        let old = [entry("/p/a", true, false), entry("/p/b", false, false)];
        let new = [entry("/p/a", true, false), entry("/p/c", false, false)];
        assert_eq!(
            merge_steps(&old, &new),
            [
                MergeStep::Remove {
                    path: PathBuf::from("/p/b")
                },
                MergeStep::Insert {
                    entry: entry("/p/c", false, false)
                }
            ]
        );
    }

    #[test]
    fn an_ignored_flag_flip_rebinds_the_same_row() {
        let old = [entry("/p/src", true, false)];
        let new = [entry("/p/src", true, true)];
        assert_eq!(
            merge_steps(&old, &new),
            [MergeStep::Rebind {
                entry: entry("/p/src", true, true)
            }]
        );
    }

    #[test]
    fn a_kind_change_replaces_the_row() {
        let old = [entry("/p/thing", true, false)];
        let new = [entry("/p/thing", false, false)];
        assert_eq!(
            merge_steps(&old, &new),
            [MergeStep::Replace {
                path: PathBuf::from("/p/thing"),
                entry: entry("/p/thing", false, false)
            }]
        );
    }
}
