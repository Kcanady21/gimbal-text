// SPDX-License-Identifier: GPL-3.0-or-later
//! Quick open: Ctrl+P, a centred panel, the project's paths ranked by
//! `gt-core`'s matcher, and Enter to open one.
//!
//! The file list walks once per project and is kept for the window. It is
//! clearable on a project change, a Show Ignored Files change and any tree
//! monitor event, and the next open after 30 seconds walks again. Ranking runs
//! on a short-lived thread so typing never waits for 100,000 paths.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib, pango};

use crate::look::css::quick_panel_width;
use crate::look::tokens::{GAP_M, QUICK_MAX_H, TEXT_ROW, scaled, ui_text_px};
use crate::window::EditorWindow;
use gt_core::quick_open::{self, Ranked};
use gt_core::search::char_range_to_bytes;
use gt_core::walk::{Walk, WalkEvent, WalkOptions};

/// A list older than this walks again on the next open.
const STALE_AFTER: Duration = Duration::from_secs(30);
/// Typing settles this long before ranking starts.
const RANK_DELAY: Duration = Duration::from_millis(30);
/// Walk batches arriving quicker than this share one re-rank.
const RERANK_DELAY: Duration = Duration::from_millis(80);

/// One row in the popup's list.
#[derive(Clone, Debug)]
struct QuickRow {
    path: PathBuf,
    name: String,
    folder: String,
    /// Character positions in `name` to draw bold.
    name_bold: Vec<u32>,
    /// Character positions in `folder` to draw bold.
    folder_bold: Vec<u32>,
}

pub struct QuickOpen {
    panel: gtk::Box,
    backdrop: gtk::Box,
    entry: gtk::Entry,
    hint: gtk::Label,
    cap_note: gtk::Label,
    list: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    model: gio::ListStore,
    selection: gtk::SingleSelection,
    rows: RefCell<Vec<QuickRow>>,
    /// Project-relative paths (or absolute ones without a project), in walk
    /// order. Rebuilt only when a walk starts.
    paths: RefCell<Vec<String>>,
    /// The shared copy a ranking thread reads. Made again after a walk batch
    /// so a long walk does not copy the whole list per batch.
    snapshot: RefCell<Option<Arc<Vec<String>>>>,
    walked_at: RefCell<Option<Instant>>,
    walk: RefCell<Option<Walk>>,
    walk_generation: Cell<u64>,
    rank_cancel: RefCell<Option<Arc<AtomicBool>>>,
    rank_generation: Cell<u64>,
    rank_source: RefCell<Option<glib::SourceId>>,
    rerank_source: RefCell<Option<glib::SourceId>>,
    project: RefCell<Option<PathBuf>>,
    visible: Cell<bool>,
    opened_at: Cell<Option<Instant>>,
    first_logged: Cell<bool>,
    scale: Cell<f64>,
    /// The window's current content width; 0 until it is allocated. The panel
    /// narrows to fit a window smaller than `QUICK_W` at the scale.
    window_width: Cell<i32>,
    ui: RefCell<Weak<EditorWindow>>,
}

impl QuickOpen {
    pub fn new(scale: f64) -> Rc<Self> {
        let backdrop = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        backdrop.add_css_class("gl-quick-backdrop");
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);
        backdrop.set_can_focus(false);
        backdrop.set_visible(false);

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add_css_class("gl-quick");
        panel.set_halign(gtk::Align::Center);
        panel.set_valign(gtk::Align::Start);
        panel.set_visible(false);

        let field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        field.add_css_class("gl-field");
        field.set_hexpand(true);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Go to File"));
        entry.set_hexpand(true);
        entry.set_width_chars(12);
        field.append(&entry);
        panel.append(&field);

        let hint = gtk::Label::new(Some("Open a folder to search all its files."));
        hint.add_css_class("gl-quick-hint");
        hint.set_xalign(0.0);
        hint.set_ellipsize(pango::EllipsizeMode::End);
        hint.set_visible(false);
        panel.append(&hint);

        let cap_note = gtk::Label::new(Some("The list stops at 200,000 files."));
        cap_note.add_css_class("gl-quick-hint");
        cap_note.set_xalign(0.0);
        cap_note.set_visible(false);
        panel.append(&cap_note);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(scaled(QUICK_MAX_H, scale));
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::ListItemFactory>);
        list.set_single_click_activate(true);
        list.add_css_class("gl-quick-list");
        scroller.set_child(Some(&list));
        panel.append(&scroller);

        let quick = Rc::new(Self {
            panel,
            backdrop,
            entry,
            hint,
            cap_note,
            list,
            scroller,
            model,
            selection,
            rows: RefCell::new(Vec::new()),
            paths: RefCell::new(Vec::new()),
            snapshot: RefCell::new(None),
            walked_at: RefCell::new(None),
            walk: RefCell::new(None),
            walk_generation: Cell::new(0),
            rank_cancel: RefCell::new(None),
            rank_generation: Cell::new(0),
            rank_source: RefCell::new(None),
            rerank_source: RefCell::new(None),
            project: RefCell::new(None),
            visible: Cell::new(false),
            opened_at: Cell::new(None),
            first_logged: Cell::new(false),
            scale: Cell::new(scale),
            window_width: Cell::new(0),
            ui: RefCell::new(Weak::new()),
        });
        quick.set_scale(scale);
        quick.build_factory();
        quick.wire_entry();
        quick.wire_backdrop();
        quick
    }

    /// The panel, for the window's overlay.
    pub fn widget(&self) -> &gtk::Box {
        &self.panel
    }

    /// The click-outside layer, below the panel.
    pub fn backdrop(&self) -> &gtk::Box {
        &self.backdrop
    }

    pub fn wire(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        *self.ui.borrow_mut() = Rc::downgrade(ui);
        let weak = Rc::downgrade(self);
        self.list.connect_activate(move |_, position| {
            if let Some(quick) = weak.upgrade() {
                quick.open_position(position);
            }
        });
    }

    pub fn set_scale(&self, scale: f64) {
        self.scale.set(scale);
        self.apply_width();
        self.panel.set_margin_top(scaled(GAP_M * 2.0, scale));
        self.panel.set_margin_start(scaled(GAP_M, scale));
        self.panel.set_margin_end(scaled(GAP_M, scale));
        self.scroller
            .set_max_content_height(scaled(QUICK_MAX_H, scale));
    }

    /// The window resized: keep the panel inside it.
    pub fn set_window_width(&self, width: i32) {
        if width == self.window_width.get() {
            return;
        }
        self.window_width.set(width);
        self.apply_width();
    }

    fn apply_width(&self) {
        self.panel
            .set_width_request(quick_panel_width(self.window_width.get(), self.scale.get()));
    }

    /// The project changed, or was closed: the next open walks again.
    pub fn set_project(self: &Rc<Self>, root: Option<PathBuf>) {
        if self.project.borrow().as_ref() == root.as_ref() {
            return;
        }
        *self.project.borrow_mut() = root;
        self.invalidate();
    }

    /// Forget the file list. Called by Show Ignored Files and by every tree
    /// monitor event (create, delete, rename). An open popup rewalks so it
    /// never shows rows that no longer exist.
    pub fn invalidate(self: &Rc<Self>) {
        self.stop_walk();
        self.paths.borrow_mut().clear();
        *self.snapshot.borrow_mut() = None;
        *self.walked_at.borrow_mut() = None;
        self.cap_note.set_visible(false);
        if self.visible.get() {
            self.ensure_walk();
            self.refresh_now();
        }
    }

    pub fn toggle(self: &Rc<Self>) {
        if self.visible.get() {
            self.close();
        } else {
            self.open();
        }
    }

    pub fn open(self: &Rc<Self>) {
        if self.visible.replace(true) {
            return;
        }
        self.cancel_rank();
        self.entry.set_text("");
        self.opened_at.set(Some(Instant::now()));
        self.first_logged.set(false);
        self.backdrop.set_visible(true);
        self.panel.set_visible(true);
        self.ensure_walk();
        self.refresh_now();
        self.entry.grab_focus();
        crate::log_verbose!("quick-open", "opened");
    }

    pub fn close(self: &Rc<Self>) {
        if !self.visible.replace(false) {
            return;
        }
        self.cancel_rank();
        self.panel.set_visible(false);
        self.backdrop.set_visible(false);
        if let Some(source) = self.rank_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.rerank_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.focus_editor();
        }
        crate::log_verbose!("quick-open", "closed");
    }

    fn wire_entry(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(quick) = weak.upgrade()
                && quick.visible.get()
            {
                quick.schedule_rank();
            }
        });
        let weak = Rc::downgrade(self);
        let key = gtk::EventControllerKey::new();
        key.connect_key_pressed(move |_, keyval, _, _| {
            let Some(quick) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match keyval {
                gtk::gdk::Key::Escape => {
                    quick.close();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    quick.open_selected();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => {
                    quick.move_selection(1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => {
                    quick.move_selection(-1);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.entry.add_controller(key);
    }

    fn wire_backdrop(self: &Rc<Self>) {
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(quick) = weak.upgrade() {
                quick.close();
            }
        });
        self.backdrop.add_controller(click);
    }

    fn build_factory(self: &Rc<Self>) {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("gl-quick-row");
            let name = gtk::Label::new(None);
            name.add_css_class("gl-quick-name");
            name.set_xalign(0.0);
            name.set_ellipsize(pango::EllipsizeMode::Middle);
            let folder = gtk::Label::new(None);
            folder.add_css_class("gl-quick-folder");
            folder.set_xalign(0.0);
            folder.set_hexpand(true);
            folder.set_ellipsize(pango::EllipsizeMode::Start);
            row.append(&name);
            row.append(&folder);
            list_item.set_child(Some(&row));
            list_item.set_activatable(true);
            list_item.set_selectable(true);
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(row) = list_item.item().and_then(|item| row_of(&item)) else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            let Some(boxed) = child.downcast_ref::<gtk::Box>() else {
                return;
            };
            // Keep the labels' natural width inside the panel. At text 200 %
            // an uncapped path would widen the popup past the window.
            let max_chars = weak
                .upgrade()
                .map(|quick| {
                    let scale = quick.scale.get();
                    let text = quick
                        .ui
                        .borrow()
                        .upgrade()
                        .map(|ui| ui.state().ui_text_size())
                        .unwrap_or(1.0);
                    let text_px = f64::from(ui_text_px(TEXT_ROW, scale, text)).max(1.0);
                    (f64::from(quick.panel.width().max(1)) / (text_px * 0.55) / 2.0)
                        .floor()
                        .clamp(6.0, 48.0) as i32
                })
                .unwrap_or(24);
            let mut name = None;
            let mut folder = None;
            let mut index = 0;
            let mut widget = boxed.first_child();
            while let Some(current) = widget {
                let next = current.next_sibling();
                match index {
                    0 => name = current.downcast::<gtk::Label>().ok(),
                    1 => folder = current.downcast::<gtk::Label>().ok(),
                    _ => {}
                }
                index += 1;
                widget = next;
            }
            if let Some(label) = &name {
                label.set_text(&row.name);
                label.set_max_width_chars(max_chars);
                label.set_attributes(bold_attributes(&row.name, &row.name_bold).as_ref());
            }
            if let Some(label) = &folder {
                label.set_text(&row.folder);
                label.set_max_width_chars(max_chars);
                label.set_attributes(bold_attributes(&row.folder, &row.folder_bold).as_ref());
                label.set_visible(!row.folder.is_empty());
            }
        });
        self.list.set_factory(Some(&factory));
    }

    fn ensure_walk(self: &Rc<Self>) {
        let Some(root) = self.project.borrow().clone() else {
            return;
        };
        let stale = self
            .walked_at
            .borrow()
            .is_none_or(|walked| walked.elapsed() > STALE_AFTER);
        if !self.paths.borrow().is_empty() && !stale {
            return;
        }
        self.start_walk(root);
    }

    fn start_walk(self: &Rc<Self>, root: PathBuf) {
        self.stop_walk();
        let generation = self.walk_generation.get() + 1;
        self.walk_generation.set(generation);
        self.paths.borrow_mut().clear();
        *self.snapshot.borrow_mut() = None;
        *self.walked_at.borrow_mut() = None;
        self.cap_note.set_visible(false);
        let show_ignored = self
            .ui
            .borrow()
            .upgrade()
            .map(|ui| ui.state().config().show_ignored)
            .unwrap_or(false);
        let walk = Walk::spawn(&root, WalkOptions { show_ignored });
        let receiver = walk.receiver().clone();
        *self.walk.borrow_mut() = Some(walk);
        let weak = Rc::downgrade(self);
        crate::log!("quick-open", "walking {}", root.display());
        glib::spawn_future_local(async move {
            while let Ok(event) = receiver.recv().await {
                let Some(quick) = weak.upgrade() else {
                    return;
                };
                if quick.walk_generation.get() != generation {
                    return;
                }
                match event {
                    WalkEvent::Batch(paths) => {
                        quick.paths.borrow_mut().extend(
                            paths
                                .iter()
                                .map(|path| path.to_string_lossy().replace('\\', "/")),
                        );
                        *quick.snapshot.borrow_mut() = None;
                        if quick.visible.get() {
                            quick.schedule_rerank();
                        }
                    }
                    WalkEvent::Done(report) => {
                        *quick.walked_at.borrow_mut() = Some(Instant::now());
                        quick.cap_note.set_visible(report.truncated);
                        crate::log!(
                            "quick-open",
                            "walked {} file(s){}",
                            report.files,
                            if report.truncated {
                                "; the list was cut short at 200,000"
                            } else {
                                ""
                            }
                        );
                        if quick.visible.get() {
                            quick.schedule_rerank();
                        }
                        return;
                    }
                }
            }
        });
    }

    fn stop_walk(&self) {
        if let Some(walk) = self.walk.borrow_mut().take() {
            walk.cancel();
        }
    }

    fn schedule_rerank(self: &Rc<Self>) {
        if let Some(source) = self.rerank_source.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(RERANK_DELAY, move || {
            if let Some(quick) = weak.upgrade() {
                *quick.rerank_source.borrow_mut() = None;
                if quick.visible.get() {
                    quick.refresh_now();
                }
            }
        });
        *self.rerank_source.borrow_mut() = Some(id);
    }

    fn schedule_rank(self: &Rc<Self>) {
        if let Some(source) = self.rank_source.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(RANK_DELAY, move || {
            if let Some(quick) = weak.upgrade() {
                *quick.rank_source.borrow_mut() = None;
                quick.rank_now();
            }
        });
        *self.rank_source.borrow_mut() = Some(id);
    }

    /// Build rows at once: the empty query's tabs and recents, or no project
    /// at all. A non-empty query ranks on a thread.
    fn refresh_now(self: &Rc<Self>) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let root = self.project.borrow().clone();
        self.hint.set_visible(root.is_none());
        let (query, _, _) = self.split_query(&root);
        if query.is_empty() {
            self.cancel_rank();
            self.show_paths(empty_rows(&ui, root.as_deref()));
            return;
        }
        self.rank_now();
    }

    fn split_query(&self, root: &Option<PathBuf>) -> (String, Option<u32>, Option<u32>) {
        let text = self.entry.text().to_string();
        let root = root.clone();
        quick_open::split_query(&text, move |path| {
            root.as_ref()
                .map(|root| root.join(path).exists())
                .unwrap_or_else(|| path.exists())
        })
    }

    fn rank_now(self: &Rc<Self>) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let root = self.project.borrow().clone();
        let (query, _, _) = self.split_query(&root);
        if query.is_empty() {
            self.show_paths(empty_rows(&ui, root.as_deref()));
            return;
        }
        let cached = self.snapshot.borrow().clone();
        let paths = match &root {
            Some(_) => match cached {
                Some(paths) => paths,
                None => {
                    let snapshot = Arc::new(self.paths.borrow().clone());
                    *self.snapshot.borrow_mut() = Some(snapshot.clone());
                    snapshot
                }
            },
            // No project: the tabs and recent files are the whole list.
            None => Arc::new(no_project_paths(&ui)),
        };
        let (open, recent) = hints(&ui, root.as_deref());
        if let Some(cancel) = self.rank_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.rank_cancel.borrow_mut() = Some(cancel.clone());
        let generation = self.rank_generation.get() + 1;
        self.rank_generation.set(generation);
        let (sender, receiver) = async_channel::bounded(1);
        let thread_paths = paths.clone();
        let thread_query = query.clone();
        std::thread::Builder::new()
            .name("gt-rank".to_string())
            .spawn(move || {
                let started = Instant::now();
                let ranked = quick_open::rank_paths(
                    &thread_query,
                    &thread_paths,
                    &open,
                    &recent,
                    quick_open::LIMIT,
                );
                if !cancel.load(Ordering::Relaxed) {
                    let _ = sender.send_blocking((ranked, started.elapsed()));
                }
            })
            .ok();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok((ranked, elapsed)) = receiver.recv().await else {
                return;
            };
            let Some(quick) = weak.upgrade() else {
                return;
            };
            if quick.rank_generation.get() != generation || !quick.visible.get() {
                return;
            }
            let rows: Vec<QuickRow> = ranked
                .iter()
                .map(|entry| row_from_ranked(entry, root.as_deref()))
                .collect();
            quick.show_paths(rows);
            crate::log!(
                "quick-open",
                "ranked {} path(s) for {:?} in {} ms ({} shown)",
                paths.len(),
                query,
                elapsed.as_millis(),
                quick.rows.borrow().len()
            );
        });
    }

    fn cancel_rank(&self) {
        if let Some(cancel) = self.rank_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.rank_generation.set(self.rank_generation.get() + 1);
    }

    fn show_paths(&self, rows: Vec<QuickRow>) {
        self.model.remove_all();
        for row in &rows {
            self.model.append(&glib::BoxedAnyObject::new(row.clone()));
        }
        *self.rows.borrow_mut() = rows;
        if self.rows.borrow().is_empty() {
            self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        } else {
            self.selection.set_selected(0);
            self.list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
        if !self.first_logged.get()
            && !self.rows.borrow().is_empty()
            && let Some(opened) = self.opened_at.get()
        {
            self.first_logged.set(true);
            crate::log!(
                "quick-open",
                "first results after {} ms",
                opened.elapsed().as_millis()
            );
        }
    }

    fn move_selection(&self, delta: i32) {
        let count = self.rows.borrow().len();
        if count == 0 {
            return;
        }
        let current = self.selection.selected();
        let next = if current == gtk::INVALID_LIST_POSITION {
            if delta > 0 { 0 } else { count - 1 }
        } else {
            (current as i32 + delta).rem_euclid(count as i32) as usize
        };
        let next = next as u32;
        self.selection.set_selected(next);
        self.list.scroll_to(next, gtk::ListScrollFlags::NONE, None);
    }

    fn open_selected(self: &Rc<Self>) {
        let position = self.selection.selected();
        if position != gtk::INVALID_LIST_POSITION {
            self.open_position(position);
        }
    }

    fn open_position(self: &Rc<Self>, position: u32) {
        let Some(row) = self.rows.borrow().get(position as usize).cloned() else {
            return;
        };
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let root = self.project.borrow().clone();
        let (_, line, column) = self.split_query(&root);
        crate::log!(
            "quick-open",
            "opening {}{}",
            row.path.display(),
            match (line, column) {
                (Some(line), Some(column)) => format!(" at {line}:{column}"),
                (Some(line), None) => format!(" at line {line}"),
                _ => String::new(),
            }
        );
        self.close();
        ui.open_path_at(&row.path, line, column);
    }
}

fn row_of(object: &glib::Object) -> Option<QuickRow> {
    object
        .downcast_ref::<glib::BoxedAnyObject>()
        .and_then(|boxed| boxed.try_borrow::<QuickRow>().ok())
        .map(|row| row.clone())
}

/// The empty-query list: the open tabs in tab order, then recent files inside
/// the project that are not already open.
fn empty_rows(ui: &Rc<EditorWindow>, root: Option<&Path>) -> Vec<QuickRow> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for path in ui.tab_paths() {
        let display = display_path(&path, root);
        if let Some((name, folder)) = split_display(&display)
            && seen.insert(display.clone())
        {
            rows.push(QuickRow {
                path,
                name,
                folder,
                name_bold: Vec::new(),
                folder_bold: Vec::new(),
            });
        }
    }
    for (_, path) in ui.recent_files() {
        if let Some(root) = root
            && !path.starts_with(root)
        {
            continue;
        }
        let display = display_path(&path, root);
        if !seen.insert(display.clone()) {
            continue;
        }
        if let Some((name, folder)) = split_display(&display) {
            rows.push(QuickRow {
                path,
                name,
                folder,
                name_bold: Vec::new(),
                folder_bold: Vec::new(),
            });
        }
    }
    rows
}

/// The only candidates without a project: open tab paths, then recent files.
fn no_project_paths(ui: &Rc<EditorWindow>) -> Vec<String> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for path in ui.tab_paths() {
        let display = display_path(&path, None);
        if seen.insert(display.clone()) {
            paths.push(display);
        }
    }
    for (_, path) in ui.recent_files() {
        let display = display_path(&path, None);
        if seen.insert(display.clone()) {
            paths.push(display);
        }
    }
    paths
}

fn hints(ui: &Rc<EditorWindow>, root: Option<&Path>) -> (HashSet<String>, HashSet<String>) {
    let open: HashSet<String> = ui
        .tab_paths()
        .iter()
        .map(|path| display_path(path, root))
        .collect();
    let recent: HashSet<String> = ui
        .recent_files()
        .iter()
        .map(|(_, path)| display_path(path, root))
        .collect();
    (open, recent)
}

fn display_path(path: &Path, root: Option<&Path>) -> String {
    match root.and_then(|root| path.strip_prefix(root).ok()) {
        Some(relative) => relative.to_string_lossy().replace('\\', "/"),
        None => path.to_string_lossy().replace('\\', "/"),
    }
}

fn split_display(display: &str) -> Option<(String, String)> {
    let name = display.rsplit('/').next()?;
    let name_start = quick_open::file_name_start(display) as usize;
    let folder = if name_start == 0 {
        String::new()
    } else {
        display[..name_start.saturating_sub(1)].to_string()
    };
    Some((name.to_string(), folder))
}

fn row_from_ranked(ranked: &Ranked, root: Option<&Path>) -> QuickRow {
    let name_start = ranked.name_start;
    let name_bold = ranked
        .positions
        .iter()
        .filter(|position| **position >= name_start)
        .map(|position| position - name_start)
        .collect();
    let folder_bold = ranked
        .positions
        .iter()
        .filter(|position| **position < name_start)
        .copied()
        .collect();
    QuickRow {
        path: match root {
            Some(root) => root.join(&ranked.path),
            None => PathBuf::from(&ranked.path),
        },
        name: ranked.name().to_string(),
        folder: ranked.folder().to_string(),
        name_bold,
        folder_bold,
    }
}

/// Bold the listed character ranges of one label. Positions arrive as
/// character offsets; Pango's attribute indices are byte offsets into the
/// UTF-8 text, so each range is converted when the list is built.
fn bold_attributes(text: &str, positions: &[u32]) -> Option<pango::AttrList> {
    if positions.is_empty() {
        return None;
    }
    let length = text.chars().count() as u32;
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for position in positions {
        if *position >= length {
            continue;
        }
        match ranges.last_mut() {
            Some((_, end)) if *end == *position => *end = position + 1,
            _ => ranges.push((*position, position + 1)),
        }
    }
    let list = pango::AttrList::new();
    for (start, end) in ranges {
        let (start, end) = char_range_to_bytes(text, start, end);
        let mut attr = pango::AttrInt::new_weight(pango::Weight::Bold);
        attr.set_start_index(start);
        attr.set_end_index(end);
        list.insert(attr);
    }
    Some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_ranges_merge_neighbours() {
        let list = bold_attributes("main.rs", &[0, 1, 2, 5]).expect("attributes");
        let attributes: Vec<pango::Attribute> = list
            .iterator()
            .into_iter()
            .flat_map(|run| run.into_iter())
            .collect();
        assert_eq!(attributes.len(), 2, "{attributes:?}");
        let ints: Vec<&pango::AttrInt> = attributes
            .iter()
            .filter_map(|attr| attr.downcast_ref::<pango::AttrInt>())
            .collect();
        assert_eq!(ints.len(), 2);
        assert_eq!((ints[0].start_index(), ints[0].end_index()), (0, 3));
        assert_eq!((ints[1].start_index(), ints[1].end_index()), (5, 6));
    }

    #[test]
    fn bold_ranges_use_byte_offsets_after_a_multibyte_prefix() {
        let list = bold_attributes("café/main.rs", &[5, 6]).expect("attributes");
        let attributes: Vec<pango::Attribute> = list
            .iterator()
            .into_iter()
            .flat_map(|run| run.into_iter())
            .collect();
        assert_eq!(attributes.len(), 1, "{attributes:?}");
        let int = attributes[0]
            .downcast_ref::<pango::AttrInt>()
            .expect("an AttrInt");
        // "café" is five bytes for four characters, so the range moves by one.
        assert_eq!((int.start_index(), int.end_index()), (6, 8));
    }

    #[test]
    fn a_display_path_splits_into_name_and_folder() {
        assert_eq!(
            split_display("src/deep/main.rs"),
            Some(("main.rs".to_string(), "src/deep".to_string()))
        );
        assert_eq!(
            split_display("main.rs"),
            Some(("main.rs".to_string(), String::new()))
        );
    }

    fn labels_with_class(root: &impl IsA<gtk::Widget>, class: &str) -> Vec<gtk::Label> {
        fn walk(widget: &gtk::Widget, class: &str, out: &mut Vec<gtk::Label>) {
            if let Some(label) = widget.downcast_ref::<gtk::Label>()
                && label.has_css_class(class)
                && !label.label().is_empty()
            {
                out.push(label.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                let next = current.next_sibling();
                walk(&current, class, out);
                child = next;
            }
        }
        let mut out = Vec::new();
        let root = root.clone().upcast::<gtk::Widget>();
        walk(&root, class, &mut out);
        out
    }

    fn settle(done: impl Fn() -> bool) {
        let context = glib::MainContext::ref_thread_default();
        let deadline = Instant::now() + Duration::from_millis(2_000);
        loop {
            while context.pending() {
                let _ = context.iteration(false);
            }
            if done() || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[gtk::test]
    fn quick_open_binds_ranked_rows_and_their_bold_ranges() {
        let quick = QuickOpen::new(1.0);
        let paths = vec![
            "src/café.rs".to_string(),
            "src/main.rs".to_string(),
            "docs/maintenance.md".to_string(),
        ];
        let ranked = quick_open::rank_paths("cafe", &paths, &HashSet::new(), &HashSet::new(), 200);
        assert!(!ranked.is_empty(), "the query ranks the accented name");
        let rows: Vec<QuickRow> = ranked
            .iter()
            .map(|ranked| row_from_ranked(ranked, None))
            .collect();
        let expected_name = rows[0].name.clone();
        let expected_bold = rows[0].name_bold.clone();
        assert_eq!(expected_name, "café.rs");
        assert_eq!(expected_bold, vec![0, 1, 2, 3]);

        quick.show_paths(rows);
        quick.panel.set_visible(true);
        let window = gtk::Window::new();
        window.set_default_size(800, 600);
        window.set_child(Some(&quick.panel));
        window.present();
        settle(|| !labels_with_class(&quick.panel, "gl-quick-name").is_empty());

        let names = labels_with_class(&quick.panel, "gl-quick-name");
        let folders = labels_with_class(&quick.panel, "gl-quick-folder");
        let label = names
            .iter()
            .find(|label| label.label() == expected_name)
            .expect("the ranked row is bound");
        assert!(
            folders.iter().any(|folder| folder.label() == "src"),
            "the folder label is bound too"
        );
        let attributes: Vec<pango::Attribute> = label
            .attributes()
            .expect("the matched characters are bold")
            .iterator()
            .into_iter()
            .flat_map(|run| run.into_iter())
            .collect();
        let int = attributes
            .iter()
            .find_map(|attribute| attribute.downcast_ref::<pango::AttrInt>())
            .expect("a weight attribute");
        let (start, end) = char_range_to_bytes(
            &expected_name,
            expected_bold[0],
            expected_bold[expected_bold.len() - 1] + 1,
        );
        // "café.rs": the four matched characters are five bytes because of é.
        assert_eq!((int.start_index(), int.end_index()), (start, end));
        assert_eq!((start, end), (0, 5));
        window.destroy();
    }
}
