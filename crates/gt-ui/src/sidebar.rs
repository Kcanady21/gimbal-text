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
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib, pango};

use crate::diagnostics::{self, ProblemFilter, Severity, UiDiagnostic};
use crate::look::tokens::{GAP_M, GAP_S, scaled};
use crate::sidebar_layout;
use crate::window::{EditorWindow, ReplacePlan};
use gt_core::command::{Caller, Invocation};
use gt_core::ignored::Ignorer;
use gt_core::project::{self, compare_entries};
use gt_core::search::{self, FileMatches, SearchEvent, SearchOptions, SearchReport};

const ATTRIBUTES: &str =
    "standard::name,standard::display-name,standard::type,standard::content-type";

/// Which page the sidebar shows. Files is the project tree; Search is find in
/// files; Outline is document symbols; Problems is diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Files,
    Search,
    Outline,
    Problems,
}

/// One row of the Problems page's tree.
#[derive(Clone, Debug)]
enum ProblemRow {
    File {
        path: PathBuf,
        label: String,
        count: usize,
    },
    Entry {
        path: PathBuf,
        diagnostic: UiDiagnostic,
    },
}

/// One row of the Search page's tree.
#[derive(Clone, Debug)]
enum SearchRow {
    File {
        path: PathBuf,
        relative: String,
        count: usize,
    },
    Match {
        path: PathBuf,
        /// The file's path as the sidebar shows it, for the bind log.
        relative: String,
        line: u32,
        text: String,
        start: u32,
        end: u32,
    },
}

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
    title_row: gtk::Box,
    title_slot: gtk::Box,
    switch: gtk::Box,
    /// Holds the Files | Search switch when the title row has no room for it.
    switch_row: gtk::Box,
    title_stacked: Cell<bool>,
    files_tab: gtk::ToggleButton,
    search_tab: gtk::ToggleButton,
    outline_tab: gtk::ToggleButton,
    problems_tab: gtk::ToggleButton,
    page: Cell<Page>,
    pages: gtk::Stack,
    empty: gtk::Box,
    tree_page: gtk::Box,
    search_page: gtk::Box,
    pub(crate) outline_page: Rc<crate::outline_page::OutlinePage>,
    problems_page: gtk::Box,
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
    /// The measured panel minimum in screen pixels: `SIDEBAR_MIN` at the
    /// scale, or the widest page plus the panel's insets.
    minimum: Cell<i32>,
    /// Whether the panel is in its collapsed strip right now.
    collapsed: Cell<bool>,
    /// One page measurement is queued; repeated requests share it.
    measure_scheduled: Cell<bool>,
    /// The minimum most recently handed to the window, so a panel that has
    /// not been allocated yet does not queue the same request again.
    requested_minimum: Cell<i32>,
    next_generation: Cell<u64>,
    // ----- Search page -----
    search_pages: gtk::Stack,
    search_head: gtk::Box,
    references_head: gtk::Box,
    references_label: gtk::Label,
    references_back: gtk::Button,
    references: Cell<bool>,
    reference_targets: RefCell<HashMap<ReferenceKey, gt_core::lsp::workspace_edit::Target>>,
    search_entry: gtk::Entry,
    /// The ▸/▾ button at the field's start: shows or hides the replace row.
    search_replace_button: gtk::Button,
    search_replace_row: gtk::Box,
    search_replace: gtk::Entry,
    search_replace_all: gtk::Button,
    search_case: gtk::ToggleButton,
    search_word: gtk::ToggleButton,
    search_regex: gtk::ToggleButton,
    search_summary: gtk::Label,
    search_error: gtk::Label,
    search_list: gtk::ListView,
    search_selection: gtk::SingleSelection,
    search_model: gtk::TreeListModel,
    search_root_store: gio::ListStore,
    /// Each matching file's child store, keyed by its absolute path.
    search_stores: RefCell<HashMap<PathBuf, gio::ListStore>>,
    search_hits: RefCell<Vec<SearchHit>>,
    /// The last search's files, kept so the preview can redraw without
    /// touching disk again.
    search_results: RefCell<Vec<FileMatches>>,
    search_current: Cell<Option<usize>>,
    search_generation: Cell<u64>,
    reference_generation: Cell<u64>,
    search_handle: RefCell<Option<search::Search>>,
    search_debounce: RefCell<Option<glib::SourceId>>,
    search_preview_debounce: RefCell<Option<glib::SourceId>>,
    search_options: Cell<SearchOptions>,
    /// Whether the replace row is shown. Preview mode follows this, so an
    /// empty replace field previews a deletion.
    replace_visible: Cell<bool>,
    /// The debug-only replace hook has run once.
    #[cfg(debug_assertions)]
    test_replace_done: Cell<bool>,
    // ----- Problems page -----
    problem_filter: Cell<ProblemFilter>,
    problem_summary: gtk::Label,
    problem_list: gtk::ListView,
    problem_model: gtk::TreeListModel,
    problem_root_store: gio::ListStore,
    problem_stores: RefCell<HashMap<PathBuf, gio::ListStore>>,
    ui: RefCell<Weak<EditorWindow>>,
}

/// One match in the flat order next/previous result steps through.
type ReferenceKey = (PathBuf, u32, u32, u32);
type ReferenceFile = (
    PathBuf,
    String,
    Vec<(gt_core::lsp::workspace_edit::Target, search::Match)>,
);

#[derive(Clone, Debug, PartialEq, Eq)]
struct SearchHit {
    path: PathBuf,
    relative: String,
    line: u32,
    text: String,
    start: u32,
    end: u32,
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
        let switch = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        switch.add_css_class("gl-segments");
        let files_tab = gtk::ToggleButton::with_label("Files");
        files_tab.add_css_class("gl-segment");
        files_tab.set_tooltip_text(Some("Show the project tree"));
        let search_tab = gtk::ToggleButton::with_label("Search");
        search_tab.add_css_class("gl-segment");
        search_tab.set_group(Some(&files_tab));
        search_tab.set_tooltip_text(Some("Find in files"));
        let outline_tab = gtk::ToggleButton::with_label("Outline");
        outline_tab.add_css_class("gl-segment");
        outline_tab.set_group(Some(&files_tab));
        outline_tab.set_tooltip_text(Some("Symbols (M3d)"));
        let problems_tab = gtk::ToggleButton::with_label("Problems");
        problems_tab.add_css_class("gl-segment");
        problems_tab.set_group(Some(&files_tab));
        problems_tab.set_tooltip_text(Some("Errors and warnings"));
        files_tab.set_active(true);
        switch.append(&files_tab);
        switch.append(&search_tab);
        switch.append(&outline_tab);
        switch.append(&problems_tab);
        title_row.append(&title);
        title_row.append(&switch);
        title_row.append(&title_slot);
        root.append(&title_row);
        // Empty while the switch is in the title row; it gets the switch when
        // the measured title row cannot hold the name, the switch and the
        // collapse slot together.
        let switch_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        switch_row.add_css_class("gl-switch-row");
        root.append(&switch_row);

        let rule = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rule.add_css_class("gl-rule");
        root.append(&rule);

        let pages = gtk::Stack::new();
        pages.set_vexpand(true);
        // Each page sizes itself: the hidden page must not make the panel as
        // wide as the widest one.
        pages.set_hhomogeneous(false);
        pages.set_interpolate_size(true);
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

        // ----- Search page -----
        let search_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        search_page.add_css_class("gl-search-page");
        search_page.set_vexpand(true);

        let search_head = gtk::Box::new(gtk::Orientation::Vertical, 0);
        search_head.add_css_class("gl-search");
        let search_field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        search_field.add_css_class("gl-field");
        let search_replace_button = gtk::Button::new();
        search_replace_button.add_css_class("gl-search-expander");
        search_replace_button.set_child(Some(&gtk::Image::from_icon_name("pan-end-symbolic")));
        search_replace_button.set_tooltip_text(Some("Show the replace field"));
        search_replace_button
            .update_property(&[gtk::accessible::Property::Label("Show or hide Replace")]);
        let search_entry = gtk::Entry::new();
        search_entry.set_placeholder_text(Some("Search in files"));
        search_entry.set_hexpand(true);
        // The entry shrinks before anything is clipped; hexpand still gives it
        // the room left over in a wider panel.
        search_entry.set_width_chars(4);
        search_entry.set_max_width_chars(10);
        search_entry.add_css_class("gl-search-entry");
        search_entry.set_tooltip_text(Some(
            "Rust regular expressions. Lookaround is not supported here; the find bar uses PCRE2.",
        ));
        let search_case = search_toggle("Aa", "Match case");
        let search_word = search_toggle("ab", "Whole word");
        let search_regex = search_toggle(".*", "Regular expression (Rust syntax)");
        search_field.append(&search_replace_button);
        search_field.append(&search_entry);
        search_field.append(&search_case);
        search_field.append(&search_word);
        search_field.append(&search_regex);
        search_head.append(&search_field);

        // The replace row is under the search entry. It stays hidden until a
        // replace command or the ▸ button asks for it; its width still takes
        // part in the panel's minimum (see `measure_pages`).
        let search_replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        search_replace_row.add_css_class("gl-field");
        search_replace_row.add_css_class("gl-search-replace");
        let search_replace = gtk::Entry::new();
        search_replace.set_placeholder_text(Some("Replace with"));
        search_replace.set_hexpand(true);
        search_replace.set_width_chars(4);
        search_replace.set_max_width_chars(10);
        search_replace.set_tooltip_text(Some(
            "Use $1 or ${name} for regex captures, and $$ for a literal $. Empty deletes the match.",
        ));
        let search_replace_all = gtk::Button::from_icon_name("edit-find-replace-symbolic");
        search_replace_all.add_css_class("gl-search-replace-all");
        search_replace_all.set_tooltip_text(Some("Replace All in Files"));
        search_replace_all
            .update_property(&[gtk::accessible::Property::Label("Replace All in Files")]);
        search_replace_all.set_valign(gtk::Align::Center);
        search_replace_row.append(&search_replace);
        search_replace_row.append(&search_replace_all);
        search_replace_row.set_visible(false);
        search_head.append(&search_replace_row);

        let summary_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        summary_row.add_css_class("gl-search-summary-row");
        let search_summary = gtk::Label::new(None);
        search_summary.add_css_class("gl-search-summary");
        search_summary.set_xalign(0.0);
        search_summary.set_hexpand(true);
        search_summary.set_ellipsize(pango::EllipsizeMode::End);
        summary_row.append(&search_summary);
        let again = gtk::Button::from_icon_name("view-refresh-symbolic");
        again.add_css_class("gl-search-again");
        again.set_tooltip_text(Some("Search again (or press Enter in the field)"));
        again.update_property(&[gtk::accessible::Property::Label("Search again")]);
        again.set_valign(gtk::Align::Center);
        summary_row.append(&again);
        search_head.append(&summary_row);

        let search_error = gtk::Label::new(None);
        search_error.add_css_class("gl-search-error");
        search_error.set_xalign(0.0);
        search_error.set_wrap(true);
        search_error.set_visible(false);
        search_head.append(&search_error);
        search_page.append(&search_head);
        let references_head = gtk::Box::new(gtk::Orientation::Vertical, 0);
        references_head.set_visible(false);
        let references_label = gtk::Label::new(None);
        references_label.add_css_class("gl-reference-summary");
        references_label.set_xalign(0.0);
        references_label.set_wrap(true);
        references_head.append(&references_label);
        let references_back = gtk::Button::with_label("Back to search");
        references_back.add_css_class("gl-sidebar-open");
        references_back.set_halign(gtk::Align::Start);
        references_head.append(&references_back);
        search_page.append(&references_head);

        let search_pages = gtk::Stack::new();
        search_pages.set_vexpand(true);
        search_pages.set_hhomogeneous(false);
        search_pages.set_interpolate_size(true);
        let results = gtk::Box::new(gtk::Orientation::Vertical, 0);
        results.add_css_class("gl-tree");
        results.set_vexpand(true);
        let search_scroller = gtk::ScrolledWindow::new();
        search_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        search_scroller.set_vexpand(true);
        let search_root_store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let search_slot = sidebar_slot.clone();
        let search_model =
            gtk::TreeListModel::new(search_root_store.clone(), false, true, move |object| {
                let SearchRow::File { path, .. } = search_row_of(object)? else {
                    return None;
                };
                let sidebar = search_slot.borrow().upgrade()?;
                Some(sidebar.search_store(&path).upcast())
            });
        let search_selection = gtk::SingleSelection::new(Some(search_model.clone()));
        search_selection.set_autoselect(false);
        search_selection.set_can_unselect(true);
        let search_list =
            gtk::ListView::new(Some(search_selection.clone()), None::<gtk::ListItemFactory>);
        search_list.set_single_click_activate(true);
        search_list.add_css_class("gl-tree-list");
        search_scroller.set_child(Some(&search_list));
        results.append(&search_scroller);
        search_pages.add_named(&results, Some("results"));

        let no_project = gtk::Box::new(gtk::Orientation::Vertical, 0);
        no_project.add_css_class("gl-tree-empty");
        let no_project_label = gtk::Label::new(Some("Open a folder to search it."));
        no_project_label.set_xalign(0.0);
        no_project.append(&no_project_label);
        let open_folder = gtk::Button::with_label("Open Folder…");
        open_folder.add_css_class("gl-sidebar-open");
        open_folder.set_halign(gtk::Align::Start);
        no_project.append(&open_folder);
        search_pages.add_named(&no_project, Some("noproject"));
        search_page.append(&search_pages);
        pages.add_named(&search_page, Some("search"));

        let outline_page = crate::outline_page::OutlinePage::new();
        pages.add_named(&outline_page.root, Some("outline"));

        // ----- Problems page -----
        let problems_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        problems_page.add_css_class("gl-problems-page");
        problems_page.set_vexpand(true);
        let problems_head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        problems_head.add_css_class("gl-problems-head");
        let problem_summary = gtk::Label::new(Some("No problems"));
        problem_summary.add_css_class("gl-search-summary");
        problem_summary.set_xalign(0.0);
        problem_summary.set_hexpand(true);
        problem_summary.set_ellipsize(pango::EllipsizeMode::End);
        problems_head.append(&problem_summary);
        let problem_filter = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        problem_filter.add_css_class("gl-segments");
        let errors_tab = gtk::ToggleButton::with_label("Errors");
        errors_tab.add_css_class("gl-segment");
        errors_tab.set_tooltip_text(Some("Errors only"));
        let warnings_tab = gtk::ToggleButton::with_label("Warnings");
        warnings_tab.add_css_class("gl-segment");
        warnings_tab.set_tooltip_text(Some("Warnings only"));
        let all_tab = gtk::ToggleButton::with_label("All");
        all_tab.add_css_class("gl-segment");
        all_tab.set_tooltip_text(Some("Errors, warnings, information and hints"));
        warnings_tab.set_group(Some(&errors_tab));
        all_tab.set_group(Some(&errors_tab));
        all_tab.set_active(true);
        problem_filter.append(&errors_tab);
        problem_filter.append(&warnings_tab);
        problem_filter.append(&all_tab);
        problems_head.append(&problem_filter);
        problems_page.append(&problems_head);

        let problems_scroller = gtk::ScrolledWindow::new();
        problems_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        problems_scroller.set_vexpand(true);
        let problem_root_store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let problem_slot = sidebar_slot.clone();
        let problem_model =
            gtk::TreeListModel::new(problem_root_store.clone(), false, true, move |object| {
                let ProblemRow::File { path, .. } = problem_row_of(object)? else {
                    return None;
                };
                let sidebar = problem_slot.borrow().upgrade()?;
                sidebar
                    .problem_stores
                    .borrow()
                    .get(&path)
                    .map(|store| store.clone().upcast::<gio::ListModel>())
            });
        let problem_selection = gtk::SingleSelection::new(Some(problem_model.clone()));
        problem_selection.set_autoselect(false);
        problem_selection.set_can_unselect(true);
        let problem_list = gtk::ListView::new(
            Some(problem_selection.clone()),
            None::<gtk::ListItemFactory>,
        );
        problem_list.set_single_click_activate(true);
        problem_list.add_css_class("gl-tree-list");
        problems_scroller.set_child(Some(&problem_list));
        problems_page.append(&problems_scroller);
        pages.add_named(&problems_page, Some("problems"));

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
            title_row,
            title_slot,
            switch,
            switch_row,
            title_stacked: Cell::new(false),
            files_tab,
            search_tab,
            outline_tab,
            problems_tab,
            page: Cell::new(Page::Files),
            pages,
            empty,
            tree_page,
            search_page,
            outline_page,
            problems_page,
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
            minimum: Cell::new(0),
            collapsed: Cell::new(false),
            measure_scheduled: Cell::new(false),
            requested_minimum: Cell::new(0),
            next_generation: Cell::new(0),
            search_pages,
            search_head,
            references_head,
            references_label,
            references_back,
            references: Cell::new(false),
            reference_targets: RefCell::new(HashMap::new()),
            search_entry,
            search_replace_button,
            search_replace_row,
            search_replace,
            search_replace_all,
            search_case,
            search_word,
            search_regex,
            search_summary,
            search_error,
            search_list,
            search_selection,
            search_model,
            search_root_store,
            search_stores: RefCell::new(HashMap::new()),
            search_hits: RefCell::new(Vec::new()),
            search_results: RefCell::new(Vec::new()),
            search_current: Cell::new(None),
            search_generation: Cell::new(0),
            reference_generation: Cell::new(0),
            search_handle: RefCell::new(None),
            search_debounce: RefCell::new(None),
            search_preview_debounce: RefCell::new(None),
            search_options: Cell::new(SearchOptions::default()),
            replace_visible: Cell::new(false),
            #[cfg(debug_assertions)]
            test_replace_done: Cell::new(false),
            problem_filter: Cell::new(ProblemFilter::All),
            problem_summary,
            problem_list,
            problem_model,
            problem_root_store,
            problem_stores: RefCell::new(HashMap::new()),
            ui: RefCell::new(Weak::new()),
        });
        *sidebar_slot.borrow_mut() = Rc::downgrade(&sidebar);
        sidebar.build_factory();
        sidebar.build_search_factory();
        sidebar.build_problem_factory();
        let weak = Rc::downgrade(&sidebar);
        sidebar
            .host
            .connect_notify_local(Some("width"), move |_, _| {
                if let Some(sidebar) = weak.upgrade() {
                    sidebar.schedule_title_layout();
                }
            });
        sidebar.wire_buttons(&open, &again, &open_folder);
        sidebar.wire_problems(&errors_tab, &warnings_tab, &all_tab);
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
        let weak = Rc::downgrade(self);
        self.search_list.connect_activate(move |_, position| {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.activate_search(position);
            }
        });
        let weak = Rc::downgrade(self);
        self.problem_list.connect_activate(move |_, position| {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.activate_problem(position);
            }
        });
        let weak = Rc::downgrade(self);
        let key = gtk::EventControllerKey::new();
        key.connect_key_pressed(move |_, keyval, _, _| {
            let Some(sidebar) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if keyval == gtk::gdk::Key::Escape
                && let Some(ui) = sidebar.ui.borrow().upgrade()
            {
                ui.focus_editor();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.search_list.add_controller(key);
        let weak_ui = Rc::downgrade(ui);
        self.outline_page.filter.connect_search_changed(move |_| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.sidebar_outline().refilter();
                ui.outline_schedule_follow();
            }
        });
        let weak_ui = Rc::downgrade(ui);
        self.outline_page.list.connect_activate(move |_, position| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.state().dispatch(
                    Caller::Ui,
                    Invocation::new("outline.jump").arg("row", i64::from(position)),
                );
            }
        });
        self.outline_page
            .set_accent(ui.state().look.diagnostic_palette().2.to_hex());
        self.wire_search();
        self.install_keys();
    }

    fn wire_buttons(
        self: &Rc<Self>,
        open: &gtk::Button,
        again: &gtk::Button,
        open_folder: &gtk::Button,
    ) {
        for button in [open, open_folder] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(sidebar) = weak.upgrade()
                    && let Some(ui) = sidebar.ui.borrow().upgrade()
                {
                    ui.state()
                        .dispatch(Caller::Ui, Invocation::new("project.open-dialog"));
                }
            });
        }
        let weak = Rc::downgrade(self);
        again.connect_clicked(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && let Some(ui) = sidebar.ui.borrow().upgrade()
            {
                ui.state()
                    .dispatch(Caller::Ui, Invocation::new("search.find-in-files"));
            }
        });
        for (button, page) in [
            (self.files_tab.clone(), Page::Files),
            (self.search_tab.clone(), Page::Search),
            (self.outline_tab.clone(), Page::Outline),
            (self.problems_tab.clone(), Page::Problems),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if button.is_active()
                    && let Some(sidebar) = weak.upgrade()
                    && sidebar.page.get() != page
                {
                    sidebar.set_page(page);
                }
            });
        }
    }

    fn wire_problems(
        self: &Rc<Self>,
        errors_tab: &gtk::ToggleButton,
        warnings_tab: &gtk::ToggleButton,
        all_tab: &gtk::ToggleButton,
    ) {
        for (button, filter) in [
            (errors_tab.clone(), ProblemFilter::Errors),
            (warnings_tab.clone(), ProblemFilter::Warnings),
            (all_tab.clone(), ProblemFilter::All),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if !button.is_active() {
                    return;
                }
                let Some(sidebar) = weak.upgrade() else {
                    return;
                };
                if sidebar.problem_filter.get() == filter {
                    return;
                }
                sidebar.problem_filter.set(filter);
                sidebar.refresh_problems();
                crate::log!("problems", "filter {}", filter.label());
            });
        }
    }

    fn wire_search(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.references_back.connect_clicked(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && let Some(ui) = sidebar.ui.borrow().upgrade()
            {
                ui.state()
                    .dispatch(Caller::Ui, Invocation::new("search.clear-references"));
            }
        });
        let weak = Rc::downgrade(self);
        self.search_entry.connect_changed(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && sidebar.page.get() == Page::Search
            {
                sidebar.schedule_search();
            }
        });
        let weak = Rc::downgrade(self);
        self.search_entry.connect_activate(move |_| {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.run_search();
            }
        });
        for (button, command) in [
            (self.search_replace_button.clone(), "search.toggle-replace"),
            (self.search_replace_all.clone(), "search.replace-all"),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(sidebar) = weak.upgrade()
                    && let Some(ui) = sidebar.ui.borrow().upgrade()
                {
                    ui.state().dispatch(Caller::Ui, Invocation::new(command));
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.search_replace.connect_changed(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && sidebar.replace_visible.get()
            {
                sidebar.schedule_preview();
            }
        });
        let weak = Rc::downgrade(self);
        self.search_replace.connect_activate(move |_| {
            if let Some(sidebar) = weak.upgrade()
                && let Some(ui) = sidebar.ui.borrow().upgrade()
            {
                ui.state()
                    .dispatch(Caller::Ui, Invocation::new("search.replace-all"));
            }
        });
        for (button, set) in [
            (
                self.search_case.clone(),
                (|options: &mut SearchOptions| &mut options.case_sensitive)
                    as fn(&mut SearchOptions) -> &mut bool,
            ),
            (
                self.search_word.clone(),
                (|options: &mut SearchOptions| &mut options.whole_word)
                    as fn(&mut SearchOptions) -> &mut bool,
            ),
            (
                self.search_regex.clone(),
                (|options: &mut SearchOptions| &mut options.regex)
                    as fn(&mut SearchOptions) -> &mut bool,
            ),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if let Some(sidebar) = weak.upgrade() {
                    let mut current = sidebar.search_options.get();
                    *set(&mut current) = button.is_active();
                    sidebar.search_options.set(current);
                    if sidebar.page.get() == Page::Search {
                        sidebar.schedule_search();
                    }
                }
            });
        }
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
        self.outline_page.set_scale(scale);
        // The static minimum until the next layout measures the pages. Keep a
        // measured minimum that is already larger; the next measurement
        // replaces it with the value for this scale.
        let fallback = scaled(crate::look::tokens::SIDEBAR_MIN, scale);
        self.minimum.set(self.minimum.get().max(fallback));
        self.root.set_width_request(if self.collapsed.get() {
            sidebar_layout::strip_width(scale)
        } else {
            self.minimum.get()
        });
        self.log_page_widths();
    }

    /// The panel minimum the window should respect. It is `SIDEBAR_MIN` at the
    /// scale until the first measurement, then includes the widest page.
    pub fn minimum_width(&self) -> i32 {
        self.minimum.get()
    }

    /// Measure after the next layout, not now: the allocation changes the
    /// available width. This runs after every scale or `ui_text_size` change
    /// and after a page or project change.
    pub(crate) fn log_page_widths(self: &Rc<Self>) {
        if self.measure_scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.measure_scheduled.set(false);
                sidebar.measure_pages();
            }
        });
    }

    /// Decide the title row's shape after the next layout, without measuring
    /// the pages again.
    fn schedule_title_layout(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.update_title_layout();
            }
        });
    }

    /// Whether the title row must move the switch to its own row. Every width
    /// is measured: the first eight characters of the name (or the whole name
    /// when shorter), the switch, the collapse slot and the switch's `gap-s`
    /// margin. The panel's own content box is the room available.
    fn should_stack_title(&self, panel: i32) -> bool {
        let scale = self.scale.get();
        let content = panel - sidebar_layout::panel_insets(scale);
        let text = self.title.text();
        let sample: String = text.chars().take(8).collect();
        let name = if sample.is_empty() {
            0
        } else {
            self.title.create_pango_layout(Some(&sample)).pixel_size().0
        };
        let (switch, _, _, _) = self.switch.measure(gtk::Orientation::Horizontal, -1);
        let (slot, _, _, _) = self.title_slot.measure(gtk::Orientation::Horizontal, -1);
        sidebar_layout::title_stacks(content, name, switch, slot, scaled(GAP_S, scale))
    }

    fn update_title_layout(self: &Rc<Self>) {
        let panel = self.host.width();
        if panel <= 0 {
            return;
        }
        let stacked = self.should_stack_title(panel);
        if stacked == self.title_stacked.get() {
            return;
        }
        self.title_stacked.set(stacked);
        if stacked {
            self.title_row.remove(&self.switch);
            self.switch_row.append(&self.switch);
            self.switch_row
                .set_margin_top(scaled(GAP_S, self.scale.get()));
        } else {
            self.switch_row.remove(&self.switch);
            self.title_row
                .insert_child_after(&self.switch, Some(&self.title));
            self.switch_row.set_margin_top(0);
        }
        crate::log_verbose!(
            "sidebar",
            "title {} (panel {panel}, scale {:.2})",
            if stacked { "stacked" } else { "inline" },
            self.scale.get()
        );
        // The row's minimum changed; measure the panel again.
        self.log_page_widths();
    }

    fn measure_pages(self: &Rc<Self>) {
        // `root.width()` is its content box; the panel's full width is the
        // overlay's. That is the width the page must fit inside.
        let panel = self.host.width();
        if panel <= 0 {
            return;
        }
        self.update_title_layout();
        let scale = self.scale.get();
        let (title_min, _, _, _) = self.title_row.measure(gtk::Orientation::Horizontal, -1);
        let (switch_min, _, _, _) = self.switch_row.measure(gtk::Orientation::Horizontal, -1);
        let title_min = title_min.max(switch_min);
        let (files_min, _, _, _) = self.tree_page.measure(gtk::Orientation::Horizontal, -1);
        let (search_min, _, _, _) = self.search_page.measure(gtk::Orientation::Horizontal, -1);
        let (outline_min, _, _, _) = self
            .outline_page
            .root
            .measure(gtk::Orientation::Horizontal, -1);
        let (problems_min, _, _, _) = self.problems_page.measure(gtk::Orientation::Horizontal, -1);
        let (replace_min, _, _, _) = self
            .search_replace_row
            .measure(gtk::Orientation::Horizontal, -1);
        // The replace row is hidden most of the time, so GTK's page measure
        // may leave it out. The panel's minimum still has to hold it.
        let search_min = search_min.max(replace_min);
        let pages_min = files_min.max(search_min).max(outline_min).max(problems_min);
        let minimum = sidebar_layout::panel_minimum(scale, pages_min, search_min, title_min);
        let changed = self.minimum.replace(minimum) != minimum;
        self.root.set_width_request(if self.collapsed.get() {
            sidebar_layout::strip_width(scale)
        } else {
            minimum
        });
        crate::log_verbose!(
            "sidebar",
            "minimum {minimum} (pages files {files_min}, search {search_min}, outline {outline_min}, problems {problems_min}, title {title_min})"
        );
        // A first measurement can arrive before the window is wired, so the
        // panel may still be narrower than the minimum. Ask once per minimum;
        // the paned moves synchronously and the next idle sees the new width.
        if changed || (panel < minimum && self.requested_minimum.get() != minimum) {
            if let Some(ui) = self.ui.borrow().upgrade() {
                self.requested_minimum.set(minimum);
                ui.sidebar_minimum_changed();
            }
        } else if panel >= minimum {
            self.requested_minimum.set(0);
        }
        // Log the allocated panel one idle later, after the paned has moved.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.log_page_widths_once();
            }
        });
    }

    fn log_page_widths_once(&self) {
        let panel = self.host.width();
        if panel <= 0 {
            return;
        }
        let scale = self.scale.get();
        let (title_min, title_nat, _, _) = self.title_row.measure(gtk::Orientation::Horizontal, -1);
        let (switch_min, _, _, _) = self.switch_row.measure(gtk::Orientation::Horizontal, -1);
        let title_min = title_min.max(switch_min);
        crate::log_verbose!(
            "sidebar",
            "title min {title_min} nat {title_nat} (panel {panel}, scale {scale:.2})"
        );
        for (name, page) in [
            ("files", &self.tree_page),
            ("search", &self.search_page),
            ("outline", &self.outline_page.root),
            ("problems", &self.problems_page),
        ] {
            let (minimum, natural, _, _) = page.measure(gtk::Orientation::Horizontal, -1);
            crate::log_verbose!(
                "sidebar",
                "page {name} min {minimum} nat {natural} (panel {panel}, scale {scale:.2})"
            );
        }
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
        // The rows first: as they go, they look themselves up in the slots.
        self.root_store.remove_all();
        self.slots.borrow_mut().clear();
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
                self.stores
                    .borrow_mut()
                    .insert(root.clone(), self.root_store.clone());
                self.load_into(root.clone(), self.root_store.clone());
                self.monitor_dir(&root);
            }
            None => {
                self.title.set_text("");
                self.title.set_tooltip_text(None);
            }
        }
        self.clear_search();
        self.apply_page();
        self.log_page_widths();
        #[cfg(debug_assertions)]
        self.schedule_test_query();
    }

    /// A debug-only way to put text in the Search page without input
    /// injection. Release builds do not contain this code at all.
    #[cfg(debug_assertions)]
    fn schedule_test_query(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(50), move || {
            let Some(sidebar) = weak.upgrade() else {
                return;
            };
            let Ok(query) = std::env::var("GIMBAL_TEXT_TEST_QUERY") else {
                return;
            };
            if query.trim().is_empty() {
                return;
            }
            sidebar.set_page(Page::Search);
            sidebar.search_entry.set_text(&query);
            if let Ok(replacement) = std::env::var("GIMBAL_TEXT_TEST_REPLACE") {
                sidebar.set_replace_visible(true);
                sidebar.search_replace.set_text(&replacement);
            }
            sidebar.run_search();
        });
    }

    /// Debug builds only: after the test query's search, run Replace All
    /// without the confirmation dialog. Release builds contain no branch that
    /// reads either test variable.
    #[cfg(debug_assertions)]
    fn maybe_test_replace(self: &Rc<Self>) {
        if self.test_replace_done.replace(true) {
            return;
        }
        let Ok(replacement) = std::env::var("GIMBAL_TEXT_TEST_REPLACE") else {
            return;
        };
        if self.search_results.borrow().is_empty() {
            self.test_replace_done.set(false);
            return;
        }
        self.set_replace_visible(true);
        self.search_replace.set_text(&replacement);
        crate::log!(
            "search",
            "test hook: running Replace All without confirmation"
        );
        self.replace_all_with(false);
    }

    /// Which page the title row's switch asks for.
    fn apply_page(&self) {
        let name = match (self.page.get(), self.project.borrow().is_some()) {
            (Page::Files, true) => "tree",
            (Page::Files, false) => "empty",
            (Page::Search, _) => "search",
            (Page::Outline, _) => "outline",
            (Page::Problems, _) => "problems",
        };
        self.pages.set_visible_child_name(name);
        if self.page.get() == Page::Search {
            let inner = if self.references.get() || self.project.borrow().is_some() {
                "results"
            } else {
                "noproject"
            };
            self.search_pages.set_visible_child_name(inner);
        }
    }

    fn set_page(self: &Rc<Self>, page: Page) {
        self.page.set(page);
        if self.files_tab.is_active() != (page == Page::Files) {
            self.files_tab.set_active(page == Page::Files);
        }
        if self.search_tab.is_active() != (page == Page::Search) {
            self.search_tab.set_active(page == Page::Search);
        }
        if self.outline_tab.is_active() != (page == Page::Outline) {
            self.outline_tab.set_active(page == Page::Outline);
        }
        if self.problems_tab.is_active() != (page == Page::Problems) {
            self.problems_tab.set_active(page == Page::Problems);
        }
        self.apply_page();
        self.log_page_widths();
        if page == Page::Search {
            if self.references.get() {
                self.references_back.grab_focus();
            } else {
                self.search_entry.grab_focus();
            }
        }
        if page == Page::Problems {
            self.refresh_problems();
        }
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.outline_sync();
        }
        crate::log!(
            "sidebar",
            "page {}",
            match page {
                Page::Files => "files",
                Page::Search => "search",
                Page::Outline => "outline",
                Page::Problems => "problems",
            }
        );
    }

    pub(crate) fn show_outline(self: &Rc<Self>) {
        self.set_page(Page::Outline);
    }

    pub(crate) fn showing_outline(&self) -> bool {
        self.page.get() == Page::Outline
    }

    /// The `view.problems` entry point.
    pub fn show_problems(self: &Rc<Self>) {
        self.set_page(Page::Problems);
    }

    /// Rebuild the Problems tree from the window's documents. Called after a
    /// diagnostics publish, a file close and a filter change.
    pub(crate) fn refresh_problems(self: &Rc<Self>) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let filter = self.problem_filter.get();
        let files = ui.problem_files(filter);
        self.problem_root_store.remove_all();
        self.problem_stores.borrow_mut().clear();
        let mut total = 0usize;
        for file in files {
            total += file.entries.len();
            let store = gio::ListStore::new::<glib::BoxedAnyObject>();
            for diagnostic in &file.entries {
                store.append(&glib::BoxedAnyObject::new(ProblemRow::Entry {
                    path: file.path.clone(),
                    diagnostic: diagnostic.clone(),
                }));
            }
            self.problem_stores
                .borrow_mut()
                .insert(file.path.clone(), store);
            self.problem_root_store
                .append(&glib::BoxedAnyObject::new(ProblemRow::File {
                    path: file.path,
                    label: file.label,
                    count: file.entries.len(),
                }));
        }
        self.problem_summary.set_text(&match total {
            0 => "No problems".to_string(),
            1 => "1 problem".to_string(),
            count => format!("{count} problems"),
        });
        crate::log_verbose!("problems", "{total} row(s), filter {}", filter.label());
    }

    fn activate_problem(self: &Rc<Self>, position: u32) {
        let Some(tree_row) = self.problem_model.row(position) else {
            return;
        };
        let Some(item) = tree_row.item() else {
            return;
        };
        let Some(ProblemRow::Entry { path, diagnostic }) = problem_row_of(&item) else {
            return;
        };
        if let Some(ui) = self.ui.borrow().upgrade() {
            ui.open_problem(&path, diagnostic.line, diagnostic.start, diagnostic.end);
        }
    }

    fn build_problem_factory(self: &Rc<Self>) {
        let bind_weak = Rc::downgrade(self);
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("gl-tree-row");
            let icon = gtk::Image::new();
            icon.add_css_class("gl-problem-icon");
            icon.set_visible(false);
            let text = gtk::Label::new(None);
            text.add_css_class("gl-search-line");
            text.set_xalign(0.0);
            text.set_hexpand(true);
            text.set_ellipsize(pango::EllipsizeMode::End);
            let count = gtk::Label::new(None);
            count.add_css_class("gl-search-count");
            row.append(&icon);
            row.append(&text);
            row.append(&count);
            list_item.set_child(Some(&row));
            list_item.set_activatable(true);
            list_item.set_selectable(true);
        });
        factory.connect_bind(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(tree_row) = list_item
                .item()
                .and_then(|item| item.downcast::<gtk::TreeListRow>().ok())
            else {
                return;
            };
            let Some(row) = tree_row.item().and_then(|item| problem_row_of(&item)) else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            let Some(boxed) = child.downcast_ref::<gtk::Box>() else {
                return;
            };
            let Some(icon) = boxed
                .first_child()
                .and_then(|w| w.downcast::<gtk::Image>().ok())
            else {
                return;
            };
            let Some(text) = icon
                .next_sibling()
                .and_then(|w| w.downcast::<gtk::Label>().ok())
            else {
                return;
            };
            let Some(count) = text
                .next_sibling()
                .and_then(|w| w.downcast::<gtk::Label>().ok())
            else {
                return;
            };
            let scale = bind_weak
                .upgrade()
                .map(|sidebar| sidebar.scale.get())
                .unwrap_or(1.0);
            let indent = f64::from(tree_row.depth()) as i32 * scaled(GAP_M, scale);
            boxed.set_margin_start(indent);
            match row {
                ProblemRow::File {
                    label, count: n, ..
                } => {
                    icon.set_visible(false);
                    text.set_text(&label);
                    count.set_text(&n.to_string());
                }
                ProblemRow::Entry { diagnostic, .. } => {
                    let palette = bind_weak
                        .upgrade()
                        .and_then(|sidebar| sidebar.ui.borrow().upgrade())
                        .map(|ui| ui.state().look.diagnostic_palette());
                    let color = palette.map(|(error, warning, info)| match diagnostic.severity {
                        Severity::Error => error.to_hex(),
                        Severity::Warning => warning.to_hex(),
                        Severity::Info | Severity::Hint => info.to_hex(),
                    });
                    let icon_pixbuf = color.as_deref().and_then(|color| {
                        diagnostics::severity_pixbuf(
                            diagnostic.severity,
                            color,
                            scaled(14.0, scale),
                        )
                    });
                    if let Some(pixbuf) = icon_pixbuf {
                        #[allow(deprecated)] // GDK 4.20 replaced for_pixbuf; this is
                        // the bridge from GtkSourceView's pixbuf.
                        let texture = gtk::gdk::Texture::for_pixbuf(&pixbuf);
                        icon.set_paintable(Some(&texture));
                        icon.set_visible(true);
                    } else {
                        icon.set_visible(false);
                    }
                    text.set_text(&format!(
                        "{}: {}",
                        diagnostic.line + 1,
                        diagnostic.problem_message()
                    ));
                    count.set_text("");
                }
            }
        });
        self.problem_list.set_factory(Some(&factory));
    }

    // ----- find in files -------------------------------------------------

    #[cfg(test)]
    pub fn is_references_for_test(&self) -> bool {
        self.references.get()
    }

    pub fn search_revision(&self) -> u64 {
        self.reference_generation.get()
    }

    pub fn show_references(
        self: &Rc<Self>,
        summary: &str,
        files: impl IntoIterator<Item = ReferenceFile>,
    ) {
        self.clear_search();
        self.set_references_mode(true);
        self.references_label.set_text(summary);
        for (path, relative, mut hits) in files {
            hits.sort_by_key(|(_, found)| (found.line, found.start, found.end));
            let matches = hits
                .into_iter()
                .map(|(target, found)| {
                    self.reference_targets
                        .borrow_mut()
                        .insert((path.clone(), found.line, found.start, found.end), target);
                    found
                })
                .collect();
            self.append_file_matches(FileMatches {
                path,
                relative,
                matches,
            });
        }
        self.set_page(Page::Search);
    }

    fn set_references_mode(&self, active: bool) {
        self.references.set(active);
        self.search_head.set_visible(!active);
        self.references_head.set_visible(active);
        self.apply_page();
    }

    pub fn back_to_search(self: &Rc<Self>) {
        self.run_search();
        self.set_page(Page::Search);
    }

    /// The `search.find-in-files` entry point: show the page, fill the field
    /// from the selection, and run.
    pub fn find_in_files(self: &Rc<Self>) {
        self.clear_references_mode();
        self.set_page(Page::Search);
        if let Some(ui) = self.ui.borrow().upgrade()
            && let Some(text) = ui.selection_text()
        {
            self.search_entry.set_text(&text);
        }
        self.search_entry.select_region(0, -1);
        if self.project.borrow().is_none() {
            self.apply_page();
            return;
        }
        if !self.search_entry.text().trim().is_empty() {
            self.run_search();
        }
    }

    /// `search.replace-in-files`: the Search page with its replace field shown.
    pub fn replace_in_files(self: &Rc<Self>) {
        self.clear_references_mode();
        self.set_page(Page::Search);
        self.set_replace_visible(true);
        if let Some(ui) = self.ui.borrow().upgrade()
            && let Some(text) = ui.selection_text()
        {
            self.search_entry.set_text(&text);
        }
        if self.project.borrow().is_none() {
            self.apply_page();
            return;
        }
        if !self.search_entry.text().trim().is_empty() {
            self.run_search();
        }
        self.search_replace.grab_focus();
    }

    /// `search.toggle-replace`: show or hide the replace row.
    pub fn toggle_replace(self: &Rc<Self>) {
        self.clear_references_mode();
        self.set_page(Page::Search);
        self.set_replace_visible(!self.replace_visible.get());
    }

    pub fn set_replace_visible(self: &Rc<Self>, visible: bool) {
        if self.replace_visible.replace(visible) == visible {
            return;
        }
        self.search_replace_row.set_visible(visible);
        if let Some(image) = self
            .search_replace_button
            .child()
            .and_downcast::<gtk::Image>()
        {
            image.set_icon_name(Some(if visible {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        }
        self.search_replace_button
            .set_tooltip_text(Some(if visible {
                "Hide the replace field"
            } else {
                "Show the replace field"
            }));
        self.search_replace_button
            .update_property(&[gtk::accessible::Property::Label(if visible {
                "Hide Replace"
            } else {
                "Show Replace"
            })]);
        self.rebuild_search_rows();
        self.log_page_widths();
    }

    /// The current query, options and replacement, with the last search's
    /// files and their match counts. `None` until a search has produced rows.
    pub fn replace_plan(&self) -> Option<ReplacePlan> {
        let query = self.search_entry.text().to_string();
        if query.trim().is_empty() {
            return None;
        }
        let mut options = self.search_options.get();
        if let Some(ui) = self.ui.borrow().upgrade() {
            options.show_ignored = ui.state().config().show_ignored;
        }
        let files: Vec<(PathBuf, usize)> = self
            .search_results
            .borrow()
            .iter()
            .map(|file| (file.path.clone(), file.matches.len()))
            .collect();
        if files.is_empty() {
            return None;
        }
        Some(ReplacePlan {
            query,
            options,
            replacement: self.search_replace.text().to_string(),
            files,
        })
    }

    /// The same plan narrowed to one result row's file.
    pub fn replace_plan_for_file(&self, path: &Path) -> Option<ReplacePlan> {
        let mut plan = self.replace_plan()?;
        plan.files.retain(|(candidate, _)| candidate == path);
        (!plan.files.is_empty()).then_some(plan)
    }

    /// `search.replace-all`: ask first (unless the debug hook bypasses it),
    /// then hand the plan to the window.
    pub fn replace_all(self: &Rc<Self>) {
        self.replace_all_with(true);
    }

    fn replace_all_with(self: &Rc<Self>, confirm: bool) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        if self.search_handle.borrow().is_some() {
            ui.toast("Wait for the search to finish.");
            return;
        }
        let Some(plan) = self.replace_plan() else {
            ui.toast("Search the project first.");
            return;
        };
        let files = plan.files.len();
        let matches: usize = plan.files.iter().map(|(_, count)| *count).sum();
        if files > 100 {
            let dialog = adw::AlertDialog::new(
                Some("Too many files"),
                Some(&format!(
                    "That's {files} files. Narrow the search to 100 files or fewer."
                )),
            );
            dialog.add_response("close", "Close");
            dialog.set_close_response("close");
            dialog.choose(Some(ui.gtk_window()), None::<&gio::Cancellable>, |_| {});
            return;
        }
        let replacement = if plan.replacement.is_empty() {
            "(nothing)".to_string()
        } else {
            format!("“{}”", plan.replacement)
        };
        let body = format!(
            "Replace {matches} match{} in {files} file{} with {replacement}?\n\nThe files open as tabs with the changes. Nothing is saved until you save.",
            if matches == 1 { "" } else { "es" },
            if files == 1 { "" } else { "s" },
        );
        if !confirm {
            ui.start_replace(plan);
            return;
        }
        let dialog = adw::AlertDialog::new(Some("Replace All in Files?"), Some(&body));
        dialog.add_responses(&[("cancel", "Cancel"), ("replace", "Replace")]);
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("replace"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.choose(
            Some(ui.gtk_window()),
            None::<&gio::Cancellable>,
            move |response| {
                if response.as_str() != "replace" {
                    return;
                }
                let Some(sidebar) = weak.upgrade() else {
                    return;
                };
                let Some(ui) = sidebar.ui.borrow().upgrade() else {
                    return;
                };
                ui.start_replace(plan.clone());
            },
        );
    }

    /// Re-run the current search, after a replace changed the buffers.
    pub fn search_again(self: &Rc<Self>) {
        if self.references.get()
            || self.page.get() != Page::Search
            || self.project.borrow().is_none()
        {
            return;
        }
        if self.search_entry.text().trim().is_empty() {
            return;
        }
        self.run_search();
    }

    /// The replace field changed: rebind the rows with the new preview after a
    /// short pause, without searching the disk again.
    fn schedule_preview(self: &Rc<Self>) {
        if let Some(source) = self.search_preview_debounce.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if let Some(sidebar) = weak.upgrade() {
                *sidebar.search_preview_debounce.borrow_mut() = None;
                sidebar.rebuild_search_rows();
            }
        });
        *self.search_preview_debounce.borrow_mut() = Some(id);
    }

    /// Rebuild the result rows from the stored `FileMatches`, keeping the
    /// files that were expanded. The factory reads the replace field when it
    /// binds, so this is what refreshes every preview.
    fn rebuild_search_rows(self: &Rc<Self>) {
        let results = self.search_results.borrow().clone();
        if results.is_empty() {
            return;
        }
        let expanded = self.expanded_search_files();
        self.search_root_store.remove_all();
        self.search_stores.borrow_mut().clear();
        self.search_hits.borrow_mut().clear();
        self.reference_targets.borrow_mut().clear();
        self.search_current.set(None);
        for file in results {
            self.append_file_matches(file);
        }
        for index in 0..self.search_model.n_items() {
            let Some(row) = self.search_model.row(index) else {
                continue;
            };
            let Some(SearchRow::File { path, .. }) =
                row.item().and_then(|item| search_row_of(&item))
            else {
                continue;
            };
            if expanded.contains(&path) {
                row.set_expanded(true);
            }
        }
    }

    fn expanded_search_files(&self) -> HashSet<PathBuf> {
        let mut expanded = HashSet::new();
        for index in 0..self.search_model.n_items() {
            let Some(row) = self.search_model.row(index) else {
                continue;
            };
            if !row.is_expanded() {
                continue;
            }
            if let Some(SearchRow::File { path, .. }) =
                row.item().and_then(|item| search_row_of(&item))
            {
                expanded.insert(path);
            }
        }
        expanded
    }

    fn schedule_search(self: &Rc<Self>) {
        if let Some(source) = self.search_debounce.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(sidebar) = weak.upgrade() {
                *sidebar.search_debounce.borrow_mut() = None;
                if sidebar.page.get() == Page::Search {
                    sidebar.run_search();
                }
            }
        });
        *self.search_debounce.borrow_mut() = Some(id);
    }

    fn run_search(self: &Rc<Self>) {
        self.clear_search();
        let Some(root) = self.project.borrow().clone() else {
            self.apply_page();
            return;
        };
        let query = self.search_entry.text().to_string();
        if query.trim().is_empty() {
            return;
        }
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let mut options = self.search_options.get();
        options.show_ignored = ui.state().config().show_ignored;
        let overrides = ui.modified_buffers();
        self.search_summary.set_text("Searching…");
        let generation = self.search_generation.get() + 1;
        self.search_generation.set(generation);
        let search = search::spawn(&root, &query, options, overrides);
        let receiver = search.receiver().clone();
        *self.search_handle.borrow_mut() = Some(search);
        let started = Instant::now();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(event) = receiver.recv().await {
                let Some(sidebar) = weak.upgrade() else {
                    return;
                };
                if sidebar.search_generation.get() != generation {
                    return;
                }
                match event {
                    SearchEvent::File(file) => sidebar.add_file_matches(file),
                    SearchEvent::Failed(message) => {
                        sidebar.show_search_error(&message);
                        sidebar.search_summary.set_text("Search failed");
                    }
                    SearchEvent::Done(report) => {
                        sidebar.finish_search(report, started.elapsed(), &query);
                        return;
                    }
                }
            }
        });
    }

    fn clear_results(&self) {
        self.search_root_store.remove_all();
        self.search_stores.borrow_mut().clear();
        self.search_hits.borrow_mut().clear();
        self.search_results.borrow_mut().clear();
        self.search_current.set(None);
        self.search_summary.set_text("");
        self.show_search_error("");
    }

    fn clear_references_mode(self: &Rc<Self>) {
        if self.references.get() {
            self.clear_search();
        } else {
            self.reference_generation
                .set(self.reference_generation.get().wrapping_add(1));
        }
    }

    fn clear_search(self: &Rc<Self>) {
        self.set_references_mode(false);
        self.reference_generation
            .set(self.reference_generation.get().wrapping_add(1));
        if let Some(source) = self.search_debounce.borrow_mut().take() {
            source.remove();
        }
        if let Some(handle) = self.search_handle.borrow_mut().take() {
            handle.cancel();
        }
        self.search_generation.set(self.search_generation.get() + 1);
        self.clear_results();
    }

    fn show_search_error(&self, message: &str) {
        self.search_error.set_text(message);
        self.search_error.set_visible(!message.is_empty());
    }

    fn add_file_matches(&self, file: FileMatches) {
        self.search_results.borrow_mut().push(file.clone());
        self.append_file_matches(file);
    }

    fn append_file_matches(&self, file: FileMatches) {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let mut hits = self.search_hits.borrow_mut();
        for found in &file.matches {
            let shown = search::shown_line(&found.text, found.start, found.end);
            let prefix = format!("{}: ", found.line);
            let prefix_chars = prefix.chars().count() as u32;
            let full = format!("{prefix}{}", shown.text);
            let (byte_start, byte_end) = search::char_range_to_bytes(
                &full,
                prefix_chars + shown.start,
                prefix_chars + shown.end,
            );
            crate::log_verbose!(
                "search",
                "row {}:{} chars {}..{} bytes {}..{} shown {:?}",
                file.relative,
                found.line,
                found.start,
                found.end,
                byte_start,
                byte_end,
                shown.text
            );
            store.append(&glib::BoxedAnyObject::new(SearchRow::Match {
                path: file.path.clone(),
                relative: file.relative.clone(),
                line: found.line,
                text: found.text.clone(),
                start: found.start,
                end: found.end,
            }));
            hits.push(SearchHit {
                path: file.path.clone(),
                relative: file.relative.clone(),
                line: found.line,
                text: found.text.clone(),
                start: found.start,
                end: found.end,
            });
        }
        drop(hits);
        let count = file.matches.len();
        self.search_stores
            .borrow_mut()
            .insert(file.path.clone(), store);
        self.search_root_store
            .append(&glib::BoxedAnyObject::new(SearchRow::File {
                path: file.path,
                relative: file.relative,
                count,
            }));
    }

    fn finish_search(self: &Rc<Self>, report: SearchReport, elapsed: Duration, query: &str) {
        *self.search_handle.borrow_mut() = None;
        let mut summary = if report.cancelled {
            "Search cancelled".to_string()
        } else if report.matches == 0 {
            format!("No matches for “{query}”")
        } else {
            format!(
                "{} match{} in {} file{}",
                report.matches,
                if report.matches == 1 { "" } else { "es" },
                report.files,
                if report.files == 1 { "" } else { "s" }
            )
        };
        if report.truncated {
            summary.push_str(" · stopped at 10,000 matches");
        }
        if report.walk_truncated {
            summary.push_str(" · stopped after 200,000 files");
        }
        let skipped = [
            (report.skipped_binary, "binary"),
            (report.skipped_large, "over 16 MiB"),
            (report.skipped_unreadable, "unreadable"),
        ];
        let skipped: Vec<String> = skipped
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| format!("{count} {label}"))
            .collect();
        if !skipped.is_empty() {
            summary.push_str(&format!(" · skipped {}", skipped.join(", ")));
        }
        self.search_summary.set_text(&summary);
        crate::log!(
            "search",
            "{} matches in {} files in {} ms{}",
            report.matches,
            report.files,
            elapsed.as_millis(),
            if report.truncated {
                " (cut short at 10,000)"
            } else {
                ""
            }
        );
        #[cfg(debug_assertions)]
        self.maybe_test_replace();
    }

    fn search_store(self: &Rc<Self>, path: &Path) -> gio::ListStore {
        if let Some(store) = self.search_stores.borrow().get(path) {
            return store.clone();
        }
        gio::ListStore::new::<glib::BoxedAnyObject>()
    }

    fn build_search_factory(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let setup_weak = weak.clone();
        let bind_weak = Rc::downgrade(self);
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("gl-tree-row");
            let text = gtk::Label::new(None);
            text.add_css_class("gl-search-line");
            text.set_xalign(0.0);
            text.set_hexpand(true);
            text.set_ellipsize(pango::EllipsizeMode::End);
            let count = gtk::Label::new(None);
            count.add_css_class("gl-search-count");
            row.append(&text);
            row.append(&count);
            list_item.set_child(Some(&row));
            list_item.set_activatable(true);
            list_item.set_selectable(true);

            let weak_item = list_item.downgrade();
            let weak = setup_weak.clone();
            let click = gtk::GestureClick::new();
            click.set_button(3);
            click.connect_pressed(move |gesture, _, _, _| {
                let (Some(sidebar), Some(list_item)) = (weak.upgrade(), weak_item.upgrade()) else {
                    return;
                };
                // `search_list`'s model is a `TreeListModel` with passthrough
                // off, so the list item is a `TreeListRow`; its `item()` is the
                // `BoxedAnyObject` holding the `SearchRow`.
                let Some(tree_row) = list_item
                    .item()
                    .and_then(|item| item.downcast::<gtk::TreeListRow>().ok())
                else {
                    return;
                };
                let Some(row) = tree_row.item().and_then(|item| search_row_of(&item)) else {
                    return;
                };
                let Some(widget) = gesture.widget() else {
                    return;
                };
                sidebar.search_context_menu(&row, &widget);
            });
            row.add_controller(click);
        });
        factory.connect_bind(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(tree_row) = list_item
                .item()
                .and_then(|item| item.downcast::<gtk::TreeListRow>().ok())
            else {
                return;
            };
            let Some(row) = tree_row.item().and_then(|item| search_row_of(&item)) else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            let Some(boxed) = child.downcast_ref::<gtk::Box>() else {
                return;
            };
            // A match row sits under its file row, indented like the tree's
            // own children.
            let scale = bind_weak
                .upgrade()
                .map(|sidebar| sidebar.scale.get())
                .unwrap_or(1.0);
            let indent = f64::from(tree_row.depth()) as i32 * scaled(GAP_M, scale);
            boxed.set_margin_start(indent);
            let mut text_label = None;
            let mut count_label = None;
            let mut index = 0;
            let mut widget = boxed.first_child();
            while let Some(current) = widget {
                let next = current.next_sibling();
                match index {
                    0 => text_label = current.downcast::<gtk::Label>().ok(),
                    1 => count_label = current.downcast::<gtk::Label>().ok(),
                    _ => {}
                }
                index += 1;
                widget = next;
            }
            match row {
                SearchRow::File {
                    relative, count, ..
                } => {
                    crate::log_verbose!("search", "bound {relative}");
                    if let Some(label) = &text_label {
                        label.set_text(&relative);
                        label.set_attributes(None);
                        label.set_tooltip_text(None);
                        label.remove_css_class("gl-search-hit-line");
                    }
                    if let Some(label) = &count_label {
                        label.set_text(&count.to_string());
                        label.set_visible(true);
                    }
                }
                SearchRow::Match {
                    relative,
                    line,
                    text,
                    start,
                    end,
                    ..
                } => {
                    let prefix = format!("{line}: ");
                    let shown = search::shown_line(&text, start, end);
                    crate::log_verbose!("search", "bound {relative}:{line} {:?}", shown.text);
                    let preview = bind_weak.upgrade().and_then(|sidebar| {
                        if sidebar.references.get() || !sidebar.replace_visible.get() {
                            return None;
                        }
                        Some(preview_line(
                            line,
                            &text,
                            start,
                            end,
                            &sidebar.search_entry.text(),
                            sidebar.search_options.get(),
                            &sidebar.search_replace.text(),
                        ))
                    });
                    if let Some(label) = &text_label {
                        match &preview {
                            Some(preview) => {
                                label.set_text(&preview.text);
                                label.set_attributes(
                                    preview_attributes(
                                        label,
                                        &preview.text,
                                        preview.old_start,
                                        preview.old_end,
                                        preview.new_start,
                                        preview.new_end,
                                    )
                                    .as_ref(),
                                );
                            }
                            None => {
                                let full = format!("{prefix}{}", shown.text);
                                let prefix_chars = prefix.chars().count() as u32;
                                label.set_text(&full);
                                label.set_attributes(
                                    match_attributes(
                                        label,
                                        &full,
                                        prefix_chars + shown.start,
                                        prefix_chars + shown.end,
                                    )
                                    .as_ref(),
                                );
                            }
                        }
                        label.set_tooltip_text(Some(&search::tooltip_line(&text)));
                        label.add_css_class("gl-search-hit-line");
                    }
                    if let Some(label) = &count_label {
                        label.set_visible(false);
                    }
                }
            }
        });
        self.search_list.set_factory(Some(&factory));
    }

    fn activate_search(self: &Rc<Self>, position: u32) {
        let Some(tree_row) = self.search_model.row(position) else {
            return;
        };
        let Some(row) = tree_row.item().and_then(|item| search_row_of(&item)) else {
            return;
        };
        match row {
            SearchRow::File { .. } => {
                tree_row.set_expanded(!tree_row.is_expanded());
            }
            SearchRow::Match {
                path,
                line,
                start,
                end,
                ..
            } => {
                if let Some(index) = self.search_hits.borrow().iter().position(|hit| {
                    hit.path == path && hit.line == line && hit.start == start && hit.end == end
                }) {
                    self.search_current.set(Some(index));
                }
                self.jump_to_hit(&path, line, start, end);
            }
        }
    }

    /// F8 / Shift+F8: step through matches in search order, wrapping.
    pub fn search_step(self: &Rc<Self>, forward: bool) {
        let hits = self.search_hits.borrow();
        if hits.is_empty() {
            return;
        }
        let count = hits.len();
        let next = match self.search_current.get() {
            Some(current) => {
                if forward {
                    (current + 1) % count
                } else {
                    (current + count - 1) % count
                }
            }
            None if forward => 0,
            None => count - 1,
        };
        let hit = hits[next].clone();
        drop(hits);
        self.search_current.set(Some(next));
        self.jump_to_hit(&hit.path, hit.line, hit.start, hit.end);
        self.select_search_hit(&hit);
        crate::log_verbose!(
            "search",
            "result {} of {}: {}:{}",
            next + 1,
            count,
            hit.relative,
            hit.line
        );
    }

    fn jump_to_hit(&self, path: &Path, line: u32, start: u32, end: u32) {
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        if let Some(target) = self
            .reference_targets
            .borrow()
            .get(&(path.to_path_buf(), line, start, end))
            .cloned()
        {
            ui.jump_target(target);
        } else {
            ui.jump_search_match(path, line, start, end);
        }
    }

    fn select_search_hit(&self, hit: &SearchHit) {
        let count = self.search_model.n_items();
        for index in 0..count {
            let Some(row) = self.search_model.row(index) else {
                continue;
            };
            let Some(SearchRow::Match {
                path, line, start, ..
            }) = row.item().and_then(|item| search_row_of(&item))
            else {
                continue;
            };
            if path == hit.path && line == hit.line && start == hit.start {
                self.search_selection.set_selected(index);
                self.search_list
                    .scroll_to(index, gtk::ListScrollFlags::FOCUS, None);
                return;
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
        self.collapsed.set(collapsed);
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
            self.minimum.get()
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
            // A row that is not bound gets no `notify::expanded`, so do the
            // bookkeeping here too. It is safe to call twice.
            self.set_folder_expanded(&ancestors[index], true);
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
            // The expander's own handler holds the row.
            let expander = expander.as_ref().map(|expander| expander.downgrade());
            let handler = row.connect_expanded_notify(move |row| {
                let Some(sidebar) = weak.upgrade() else {
                    return;
                };
                if let Some(expander) = expander.as_ref().and_then(|expander| expander.upgrade()) {
                    expander.set_icon_name(if row.is_expanded() {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    });
                }
                if row.is_expanded() {
                    sidebar.set_folder_expanded(&path, true);
                } else {
                    sidebar.set_folder_expanded(&path, false);
                }
            });
            *expanded_slot.borrow_mut() = Some(handler);

            if entry.is_dir {
                sidebar.set_folder_expanded(&entry.path, row.is_expanded());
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
        crate::popover::hang_once(&popover, anchor);
        popover.popup();
    }

    /// The Search page's right-click menu. A file row offers Replace in This
    /// File; a match row offers Replace This Match. Both end in commands from
    /// the registry.
    fn search_context_menu(self: &Rc<Self>, row: &SearchRow, anchor: &gtk::Widget) {
        if self.references.get() {
            return;
        }
        let Some(ui) = self.ui.borrow().upgrade() else {
            return;
        };
        let popover = gtk::Popover::new();
        popover.set_has_arrow(false);
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.add_css_class("gl-menu");
        match row {
            SearchRow::File { path, relative, .. } => {
                let path = path.to_string_lossy().into_owned();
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
                    "Replace in This File",
                    Invocation::new("search.replace-in-file").arg("path", path.clone()),
                    None,
                ));
                menu.append(&sidebar_rule());
                let label = format!("Copy Path ({relative})");
                menu.append(&sidebar_menu_item(
                    &ui,
                    &popover,
                    &label,
                    Invocation::new("tree.copy-path").arg("path", path.clone()),
                    None,
                ));
                menu.append(&sidebar_menu_item(
                    &ui,
                    &popover,
                    "Show in Files",
                    Invocation::new("tree.show-in-files").arg("path", path),
                    None,
                ));
            }
            SearchRow::Match {
                path,
                line,
                start,
                end,
                ..
            } => {
                let path = path.to_string_lossy().into_owned();
                menu.append(&sidebar_menu_item(
                    &ui,
                    &popover,
                    "Replace This Match",
                    Invocation::new("search.replace-match")
                        .arg("path", path.clone())
                        .arg("line", i64::from(*line))
                        .arg("start", i64::from(*start))
                        .arg("end", i64::from(*end)),
                    None,
                ));
                menu.append(&sidebar_rule());
                menu.append(&sidebar_menu_item(
                    &ui,
                    &popover,
                    "Copy Path",
                    Invocation::new("tree.copy-path").arg("path", path),
                    None,
                ));
            }
        }
        popover.set_child(Some(&menu));
        crate::popover::hang_once(&popover, anchor);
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

    /// One place for expand and collapse bookkeeping. The row's handler, the
    /// bind, and reveal all call it, and calling it twice is harmless.
    ///
    /// Collapsing a folder drops the monitors of every expanded folder below
    /// it and forgets them, but keeps their stores: re-expanding is then a
    /// cheap merge.
    fn set_folder_expanded(self: &Rc<Self>, path: &Path, expanded: bool) {
        if expanded {
            if self.expanded.borrow().contains(path) {
                return;
            }
            self.expanded.borrow_mut().insert(path.to_path_buf());
            self.monitor_dir(path);
            // `child_store` already started the first read.
            if !self.fresh.borrow_mut().remove(path) {
                self.refresh_dir(path);
            }
            return;
        }
        let below: Vec<PathBuf> = self
            .expanded
            .borrow()
            .iter()
            .filter(|key| key.as_path() == path || key.starts_with(path))
            .cloned()
            .collect();
        for key in below {
            self.expanded.borrow_mut().remove(&key);
            self.drop_monitor(&key);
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
            if let Some(ui) = sidebar.ui.borrow().upgrade() {
                ui.files_changed();
            }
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

fn search_row_of(object: &glib::Object) -> Option<SearchRow> {
    object
        .downcast_ref::<glib::BoxedAnyObject>()
        .and_then(|boxed| boxed.try_borrow::<SearchRow>().ok())
        .map(|row| row.clone())
}

fn problem_row_of(object: &glib::Object) -> Option<ProblemRow> {
    object
        .downcast_ref::<glib::BoxedAnyObject>()
        .and_then(|boxed| boxed.try_borrow::<ProblemRow>().ok())
        .map(|row| row.clone())
}

fn search_toggle(label: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::with_label(label);
    button.add_css_class("gl-field-toggle");
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
}

/// One match row's preview: the whole `{line}: …` label, plus the character
/// ranges of the old match (struck through and dimmed) and the replacement
/// (accented).
#[derive(Clone, Debug, PartialEq, Eq)]
struct PreviewLine {
    text: String,
    old_start: u32,
    old_end: u32,
    new_start: u32,
    new_end: u32,
}

/// Build a match row's preview with the replacement expanded for this one
/// match. `start` and `end` are character offsets into the whole line, as the
/// match row carries them; `shown_line` decides the window.
fn preview_line(
    line: u32,
    text: &str,
    start: u32,
    end: u32,
    query: &str,
    options: SearchOptions,
    replacement: &str,
) -> PreviewLine {
    let shown = search::shown_line(text, start, end);
    let only = start..end;
    let replacement_text = search::replace_in_text(
        text,
        query,
        options,
        replacement,
        Some(std::slice::from_ref(&only)),
    )
    .1
    .first()
    .map(|edit| edit.text.clone())
    .unwrap_or_else(|| replacement.to_string());
    let prefix = format!("{line}: ");
    let prefix_chars = prefix.chars().count() as u32;
    let before: String = shown.text.chars().take(shown.start as usize).collect();
    let old: String = shown
        .text
        .chars()
        .skip(shown.start as usize)
        .take((shown.end - shown.start) as usize)
        .collect();
    let after: String = shown.text.chars().skip(shown.end as usize).collect();
    let old_start = prefix_chars + shown.start;
    let old_end = old_start + old.chars().count() as u32;
    let new_start = old_end;
    let new_end = new_start + replacement_text.chars().count() as u32;
    PreviewLine {
        text: format!("{prefix}{before}{old}{replacement_text}{after}"),
        old_start,
        old_end,
        new_start,
        new_end,
    }
}

/// Strikethrough and dim the old match, then accent the replacement.
#[allow(deprecated)]
fn preview_attributes(
    label: &gtk::Label,
    text: &str,
    old_start: u32,
    old_end: u32,
    new_start: u32,
    new_end: u32,
) -> Option<pango::AttrList> {
    let accent = label
        .style_context()
        .lookup_color("accent_color")
        .map(|accent| {
            let channel = |value: f32| (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
            (
                channel(accent.red()),
                channel(accent.green()),
                channel(accent.blue()),
            )
        });
    preview_attributes_with(text, old_start, old_end, new_start, new_end, accent)
}

/// The widget-free half of [`preview_attributes`].
fn preview_attributes_with(
    text: &str,
    old_start: u32,
    old_end: u32,
    new_start: u32,
    new_end: u32,
    accent: Option<(u16, u16, u16)>,
) -> Option<pango::AttrList> {
    let list = pango::AttrList::new();
    let mut any = false;
    let (old_start, old_end) = search::char_range_to_bytes(text, old_start, old_end);
    if old_end > old_start {
        let mut strike = pango::AttrInt::new_strikethrough(true);
        strike.set_start_index(old_start);
        strike.set_end_index(old_end);
        list.insert(strike);
        let mut dim = pango::AttrInt::new_foreground_alpha(0x7000);
        dim.set_start_index(old_start);
        dim.set_end_index(old_end);
        list.insert(dim);
        any = true;
    }
    let (new_start, new_end) = search::char_range_to_bytes(text, new_start, new_end);
    if new_end > new_start {
        if let Some((red, green, blue)) = accent {
            let mut color = pango::AttrColor::new_foreground(red, green, blue);
            color.set_start_index(new_start);
            color.set_end_index(new_end);
            list.insert(color);
        }
        any = true;
    }
    any.then_some(list)
}

/// Bold and accent the match's character range inside `{line}: {text}`. The
/// accent is the theme's, looked up now; a stylesheet change is picked up on
/// the next bind, like the rest of the list.
///
/// `start` and `end` are character offsets into `text`; Pango's attribute
/// indices are byte offsets, so the builder converts them.
///
/// `style_context`/`lookup_color` are deprecated since GTK 4.10 but remain the
/// only way to read a named theme colour in code; Pango attributes cannot name
/// a CSS colour. The next bind after a theme change uses the new value.
#[allow(deprecated)]
fn match_attributes(
    label: &gtk::Label,
    text: &str,
    start: u32,
    end: u32,
) -> Option<pango::AttrList> {
    let accent = label
        .style_context()
        .lookup_color("accent_color")
        .map(|accent| {
            let channel = |value: f32| (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
            (
                channel(accent.red()),
                channel(accent.green()),
                channel(accent.blue()),
            )
        });
    match_attributes_with(text, start, end, accent)
}

/// The widget-free half of [`match_attributes`], so the byte conversion can
/// be tested without a GTK label.
fn match_attributes_with(
    text: &str,
    start: u32,
    end: u32,
    accent: Option<(u16, u16, u16)>,
) -> Option<pango::AttrList> {
    let (start, end) = search::char_range_to_bytes(text, start, end);
    if end <= start {
        return None;
    }
    let list = pango::AttrList::new();
    let mut weight = pango::AttrInt::new_weight(pango::Weight::Bold);
    weight.set_start_index(start);
    weight.set_end_index(end);
    list.insert(weight);
    if let Some((red, green, blue)) = accent {
        let mut color = pango::AttrColor::new_foreground(red, green, blue);
        color.set_start_index(start);
        color.set_end_index(end);
        list.insert(color);
    }
    Some(list)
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
    let popover = popover.downgrade();
    button.connect_clicked(move |_| {
        let popover = popover.upgrade();
        if let Some(popover) = &popover {
            popover.popdown();
        }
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

    #[test]
    fn a_preview_shows_the_old_match_then_the_replacement() {
        let preview = preview_line(
            1,
            "café needle",
            5,
            11,
            "needle",
            SearchOptions::default(),
            "hit",
        );
        assert_eq!(preview.text, "1: café needlehit");
        assert_eq!((preview.old_start, preview.old_end), (8, 14));
        assert_eq!((preview.new_start, preview.new_end), (14, 17));

        let preview = preview_line(
            1,
            "café needle",
            5,
            11,
            "needle",
            SearchOptions::default(),
            "",
        );
        assert_eq!(preview.text, "1: café needle");
        assert_eq!((preview.new_start, preview.new_end), (14, 14));
    }

    #[test]
    fn a_preview_expands_a_regex_capture_for_this_match() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let preview = preview_line(3, "name: Ada", 0, 9, r"name: (\w+)", options, "$1!");
        assert_eq!(preview.text, "3: name: AdaAda!");
    }

    #[test]
    fn preview_attributes_strike_the_old_text_and_colour_the_new() {
        let list =
            preview_attributes_with("1: café needlehit", 8, 14, 14, 17, Some((0xffff, 0, 0)))
                .expect("preview attributes");
        let attributes: Vec<pango::Attribute> = list
            .iterator()
            .into_iter()
            .flat_map(|run| run.into_iter())
            .collect();
        let strike = attributes
            .iter()
            .filter_map(|attribute| attribute.downcast_ref::<pango::AttrInt>())
            .find(|attribute| attribute.value() != 0 && attribute.start_index() == 9)
            .expect("a strike attribute");
        assert_eq!((strike.start_index(), strike.end_index()), (9, 15));
        let colour = attributes
            .iter()
            .filter_map(|attribute| attribute.downcast_ref::<pango::AttrColor>())
            .next()
            .expect("an accent colour");
        // "1: " is three bytes and "café " is six, so the old match starts at
        // byte 9 and the replacement after it at 15.
        assert_eq!((colour.start_index(), colour.end_index()), (15, 18));
    }

    #[test]
    fn match_attributes_use_byte_offsets_after_a_non_ascii_prefix() {
        let full = "12: café needle";
        let prefix = "12: ".chars().count() as u32;
        let start = prefix + "café ".chars().count() as u32;
        let end = start + "needle".chars().count() as u32;
        let list = match_attributes_with(full, start, end, None).expect("attributes");
        let attributes: Vec<pango::Attribute> = list
            .iterator()
            .into_iter()
            .flat_map(|run| run.into_iter())
            .collect();
        let ints: Vec<&pango::AttrInt> = attributes
            .iter()
            .filter_map(|attribute| attribute.downcast_ref::<pango::AttrInt>())
            .collect();
        assert_eq!(ints.len(), 1);
        // "12: " is four bytes; "café " is six bytes for five characters.
        assert_eq!((ints[0].start_index(), ints[0].end_index()), (10, 16));
    }

    /// Every label below `root` with `class`, in widget-tree order. The list's
    /// bound rows appear here only if the factory really ran.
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

    /// Run the main loop until `done` or a short deadline, so a realised
    /// `ListView` can allocate and bind its visible rows.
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
    fn search_rows_bind_their_labels_and_match_attributes() {
        let sidebar = Sidebar::new();
        sidebar.set_scale(1.0);
        sidebar.add_file_matches(FileMatches {
            path: PathBuf::from("/p/src/notes.md"),
            relative: "src/notes.md".to_string(),
            matches: vec![gt_core::search::Match {
                line: 1,
                text: "café needle".to_string(),
                start: 5,
                end: 11,
            }],
        });
        sidebar.add_file_matches(FileMatches {
            path: PathBuf::from("/p/a.txt"),
            relative: "a.txt".to_string(),
            matches: vec![gt_core::search::Match {
                line: 2,
                text: "needle".to_string(),
                start: 0,
                end: 6,
            }],
        });
        // The results page is hidden in a fresh sidebar; show it without a
        // project so the list is allocated.
        sidebar.pages.set_visible_child_name("search");
        sidebar.search_pages.set_visible_child_name("results");

        let window = gtk::Window::new();
        window.set_default_size(600, 400);
        window.set_child(Some(sidebar.widget()));
        window.present();
        settle(|| labels_with_class(sidebar.widget(), "gl-search-line").len() >= 4);

        let labels = labels_with_class(sidebar.widget(), "gl-search-line");
        assert_eq!(labels.len(), 4, "every row must be bound");
        assert_eq!(labels[0].label(), "src/notes.md");
        assert_eq!(labels[1].label(), "1: café needle");
        assert_eq!(labels[2].label(), "a.txt");
        assert_eq!(labels[3].label(), "2: needle");

        let attributes: Vec<pango::Attribute> = labels[1]
            .attributes()
            .expect("the match is highlighted")
            .iterator()
            .into_iter()
            .flat_map(|run| run.into_iter())
            .collect();
        let int = attributes
            .iter()
            .find_map(|attribute| attribute.downcast_ref::<pango::AttrInt>())
            .expect("a weight attribute");
        // Into "1: café needle", the match starts after "1: " (3 bytes) and
        // "café " (6 bytes for five characters).
        assert_eq!((int.start_index(), int.end_index()), (9, 15));
        window.destroy();
    }
}
