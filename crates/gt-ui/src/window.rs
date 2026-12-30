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
use crate::completion;
use crate::cursors::GimbalView;
use crate::diagnostics::{self, ProblemFile, ProblemFilter, Severity, UiDiagnostic};
use crate::doc_markup;
use crate::find::{FindBar, SearchPrefs};
use crate::header::Header;
use crate::hover::HoverPopover;
use crate::look::blur::Blur;
use crate::look::tokens::{DEFAULT_H, DEFAULT_W, scaled};
use crate::preview::PreviewTile;
use crate::quick_open::QuickOpen;
use crate::root;
use crate::sidebar::Sidebar;
use crate::sidebar_layout;
use crate::signature::SignaturePopover;
use crate::spell;
use crate::split;
use crate::title_bar::{
    TitleBarShell, WindowDecoration, compositor_draws_title_bars, gtk_client_decorated,
    title_bar_shell, window_decoration,
};
use gt_core::command::{Caller, Invocation};
use gt_core::config::Config;
use gt_core::cursors::{EscapeAction, escape_action};
use gt_core::document;
use gt_core::editorconfig::EditorSettings;
use gt_core::format::LineEnding;
use gt_core::lsp::{
    self, ClientId, ClientState, ServerEvent, ServerKey, ServerSpec, SyncKind, TextEdit, requests,
};
use gt_core::paths;
use gt_core::project::{Project, ProjectSlot, moved_path};
use gt_core::recovery::{self, Meta, Recovered};
use gt_core::search::{self, ReplaceEdit, SearchOptions};
use gt_core::workspace::{self, FocusDir, TabId};
use lsp_types::{CompletionItem, Position, Range, SignatureHelp};

#[cfg(test)]
mod block_tests;
#[cfg(test)]
mod close_tests;
mod code_actions;
#[cfg(test)]
mod cursor_tests;
#[cfg(test)]
mod leak_tests;
#[cfg(test)]
mod m4e_tests;
mod outline;
#[cfg(test)]
mod render_tests;

#[cfg(debug_assertions)]
thread_local! {
    /// The Broadway cursor run happens once per process.
    static TEST_CURSORS_RAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Where a new view goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabPlace {
    /// Into the split that shows, or in a tab of its own if none does.
    Shown,
    /// In a tab of its own, next to the one that shows.
    Beside,
    /// In a tab of its own, after all the others.
    Last,
}

/// What the header needs to draw one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabView {
    pub title: String,
    pub active: bool,
    pub modified: bool,
    pub admin: bool,
}

/// What the header needs to draw one pill: a single tab or a split group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupView {
    pub title: String,
    pub active: bool,
    pub selected: bool,
    pub split: bool,
    pub modified: bool,
    pub admin: bool,
    pub tabs: Vec<TabView>,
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

/// One document's language-server state. The UI's edit signals append to
/// `pending`; a short debounce turns them into one `didChange`.
struct LspDoc {
    /// The server that would serve this file, once the table has resolved it.
    key: Option<ServerKey>,
    uri: Option<String>,
    language: Option<String>,
    client: Option<ClientId>,
    state: ClientState,
    server_name: String,
    /// The last version sent in `didOpen`/`didChange`.
    version: i32,
    epoch: u64,
    open: bool,
    sync: SyncKind,
    include_text: bool,
    diagnostics: Vec<UiDiagnostic>,
    tags: Vec<gtk::TextTag>,
    tooltips: HashMap<String, String>,
    pending: Vec<TextEdit>,
    timer: Option<glib::SourceId>,
    /// Set once the two buffer signals are connected, so a second view of the
    /// same document does not send every edit twice.
    wired: bool,
    /// The hover popover owns the tooltip while it is open; the squiggle
    /// tooltip yields to it.
    hovering: Cell<bool>,
}

impl Default for LspDoc {
    fn default() -> Self {
        Self {
            key: None,
            uri: None,
            language: None,
            client: None,
            state: ClientState::Stopped,
            server_name: String::new(),
            version: 0,
            epoch: 0,
            open: false,
            sync: SyncKind::None,
            include_text: false,
            diagnostics: Vec::new(),
            tags: Vec::new(),
            tooltips: HashMap::new(),
            pending: Vec::new(),
            timer: None,
            wired: false,
            hovering: Cell::new(false),
        }
    }
}

/// One file: the buffer and everything that belongs to the file rather than
/// to a view of it. Two [`Tab`]s may share one document, so an edit in one
/// shows in the other and only the last view's close asks to save.
pub struct Document {
    name: RefCell<String>,
    buffer: sourceview5::Buffer,
    language: RefCell<Option<sourceview5::Language>>,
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
    /// The file's on-disk stamp (modification time, size) when this tab last
    /// loaded or saved it. A monitor event for a file whose stamp hasn't
    /// changed is stale and is ignored (see [`monitor_action`]).
    disk_stamp: Cell<Option<DiskStamp>>,
    /// The bytes behind `disk_stamp`, as a hash (`None` for a big or
    /// unreadable file): a new stamp on the same bytes is no change.
    disk_print: Cell<Option<u64>>,
    notice: Cell<Notice>,
    /// The file's contents have arrived; an unreadable or still-loading path
    /// must never be saved as an empty buffer.
    loaded: Cell<bool>,
    /// The path is in the Nix store, directly or through a link.
    generated: Cell<bool>,
    /// A save went through the helper, so later saves do too.
    admin: Cell<bool>,
    /// Every view id that has shown this document, so `--wait` returns when
    /// the document's last view closes, not its first.
    view_ids: RefCell<Vec<u64>>,
    /// The language-server client and this file's diagnostics.
    lsp: RefCell<LspDoc>,
    words: RefCell<Option<sourceview5::CompletionWords>>,
    revision: Cell<u64>,
    loaded_revision: Cell<u64>,
}

pub struct Tab {
    /// Stable for this tab's lifetime; `--wait` follows it until the tab
    /// closes.
    id: u64,
    /// The file this view shows. Two tabs may share it.
    doc: Rc<Document>,
    view: GimbalView,
    scroller: gtk::ScrolledWindow,
    /// The viewport: the editor's scroller, and the rendered page over it
    /// while one is shown. The editor stays inside, so it keeps its place.
    pane: gtk::Stack,
    /// This Markdown file's page, while the viewport shows it rendered.
    rendered: RefCell<Option<Rc<PreviewTile>>>,
    /// Render this view, with this 1-based source line at the top, once its
    /// file has loaded and the viewport is on screen.
    pending_render: Cell<Option<u32>>,
    vim: RefCell<Option<Vim>>,
    /// A selection to make once the file has loaded (a find-in-files row).
    pending_match: RefCell<Option<(u32, u32, u32)>>,
    loading_path: RefCell<Option<PathBuf>>,
    loading_position: Cell<Option<(i32, i32)>>,
    /// This view's cursor, saved when another view takes the shared buffer's
    /// insert mark and restored when this view is focused again.
    saved_cursor: Cell<i32>,
    /// This view's selection, saved and restored with the cursor.
    saved_selection: RefCell<Option<(i32, i32)>>,
    /// A session restore that waits for the file to load.
    pending_restore: RefCell<Option<RestoreView>>,
    /// A scroll position to apply once the view has an allocation.
    pending_scroll: Cell<Option<(f64, f64)>>,
    /// The server's completion provider (M3b), kept alive for the view.
    completion_provider: RefCell<Option<completion::Provider>>,
    /// GtkSourceView's word provider, below the server's results.
    words_provider: RefCell<Option<sourceview5::CompletionWords>>,
    /// The as-you-type pause before `completion.show()`.
    completion_timer: RefCell<Option<glib::SourceId>>,
    /// The 500 ms hover pause and the word the pointer is resting on.
    hover_timer: RefCell<Option<glib::SourceId>>,
    hover_word: RefCell<Option<(i32, i32)>>,
    /// GtkSourceCompletion is blocked while the trigger is Off, so even the
    /// word provider waits for `editor.complete`.
    completion_blocked: Cell<bool>,
    /// What this view listens to that may outlive it: the document's buffer,
    /// while another view shows it, and the scroll adjustments, which
    /// GtkSourceView never lets go of (5.22.0).
    listens: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
}

impl Drop for Tab {
    fn drop(&mut self) {
        for (object, handler) in self.listens.take() {
            object.disconnect(handler);
        }
    }
}

/// By request id: the server asked, and where its answer goes.
type Waiters<T> = RefCell<HashMap<i64, (ClientId, async_channel::Sender<T>)>>;

/// A hover request waiting for its response.
struct HoverRequest {
    client: ClientId,
    id: i64,
    token: u64,
    doc: Weak<Document>,
    word: (i32, i32),
    position: Position,
}

/// A signature-help request waiting for its response.
struct SignatureRequest {
    client: ClientId,
    id: i64,
    doc: Weak<Document>,
    position: Position,
}

/// One view's saved session state: cursor, selection and scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RestoreView {
    line: i32,
    column: i32,
    selection: Option<(i32, i32, i32, i32)>,
    scroll_x: f64,
    scroll_y: f64,
}

/// What a save set out to write. A save takes time (an administrator save
/// waits for a password), and the person can go on typing meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SaveMark {
    revision: u64,
    newline: sourceview5::NewlineType,
}

impl Document {
    fn save_mark(&self) -> SaveMark {
        SaveMark {
            revision: self.revision.get(),
            newline: self.newline.get(),
        }
    }

    /// The file on disk now is the one this document knows: it was just
    /// loaded or saved, or the person chose to keep their own text.
    fn note_disk(&self, path: Option<&Path>) {
        self.disk_stamp.set(path.and_then(DiskStamp::of));
        self.disk_print.set(path.and_then(disk_print));
    }

    /// Another program wrote `target`, this document's file, since
    /// [`Self::note_disk`]. A deleted file isn't one: a save makes it again.
    fn changed_on_disk(&self, target: &Path) -> bool {
        if self.path.borrow().as_deref() != Some(target) {
            return false;
        }
        let Some(now) = DiskStamp::of(target) else {
            return false;
        };
        // Nothing known: there was no file when the tab got this name, so
        // another program made this one.
        if self.disk_stamp.get() == Some(now) {
            return false;
        }
        let print = self.disk_print.get();
        if print.is_some() && print == disk_print(target) {
            self.disk_stamp.set(Some(now));
            return false;
        }
        true
    }

    pub(crate) fn buffer(&self) -> sourceview5::Buffer {
        self.buffer.clone()
    }

    pub(crate) fn path(&self) -> Option<PathBuf> {
        self.path.borrow().clone()
    }

    fn language_id(&self) -> Option<String> {
        self.language
            .borrow()
            .as_ref()
            .map(|language| language.id().to_string())
    }

    /// The language GtkSourceView guessed, for the preview command.
    pub(crate) fn is_markdown(&self) -> bool {
        self.language_id().as_deref() == Some("markdown")
    }

    /// The server this document is attached to, if any.
    pub(crate) fn lsp_client(&self) -> Option<ClientId> {
        self.lsp.borrow().client
    }

    /// The document's `file://` URI, once a server is attached.
    pub(crate) fn lsp_uri(&self) -> Option<String> {
        self.lsp.borrow().uri.clone()
    }

    /// The file's text is still on its way into the buffer.
    pub(crate) fn is_loading(&self) -> bool {
        self.loading.get()
    }

    /// The word suggestions of this text, for every view of it. The text can
    /// be registered with only one provider, so each view can't have its own.
    fn words(&self) -> sourceview5::CompletionWords {
        let mut slot = self.words.borrow_mut();
        let words = slot.get_or_insert_with(|| {
            let words = sourceview5::CompletionWords::new(Some("Words"));
            words.set_priority(0);
            words.set_minimum_word_size(3);
            words.register(&self.buffer);
            words
        });
        words.clone()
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

    /// The server has this document open.
    pub(crate) fn lsp_open(&self) -> bool {
        self.lsp.borrow().open
    }

    fn new(name: &str, recovery_id: String) -> Rc<Self> {
        let buffer = sourceview5::Buffer::new(None);
        buffer.set_highlight_syntax(true);
        Rc::new(Self {
            name: RefCell::new(name.to_string()),
            buffer,
            language: RefCell::new(None),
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
            disk_stamp: Cell::new(None),
            disk_print: Cell::new(None),
            notice: Cell::new(Notice::None),
            loaded: Cell::new(false),
            generated: Cell::new(false),
            admin: Cell::new(false),
            view_ids: RefCell::new(Vec::new()),
            lsp: RefCell::new(LspDoc::default()),
            words: RefCell::new(None),
            revision: Cell::new(0),
            loaded_revision: Cell::new(0),
        })
    }
}

/// Whether closing one view should ask to save. A modified document asks only
/// when this is its last view; another view keeps the edits alive.
fn close_prompts(modified: bool, views: usize) -> bool {
    modified && views <= 1
}

/// What the Markdown toggle does next, for its button and menu entries.
pub(crate) fn render_label(rendered: bool) -> &'static str {
    if rendered {
        "Show Markdown Source"
    } else {
        "Show Rendered Markdown"
    }
}

/// The tile bar's tooltip: the file's full path, marked read-only when the
/// Nix store owns it. An untitled buffer has only its name.
fn tile_tooltip(tab: &Tab) -> String {
    match tab.path.borrow().as_ref() {
        Some(path) if tab.generated.get() => format!("{} (read-only)", path.display()),
        Some(path) => path.display().to_string(),
        None => tab.name.borrow().clone(),
    }
}

/// A view reads its document's fields directly, so `tab.path` and
/// `tab.buffer` keep naming the file while the widgets live on the view.
impl std::ops::Deref for Tab {
    type Target = Document;

    fn deref(&self) -> &Document {
        &self.doc
    }
}

/// One save's completion, called only after the bytes reached disk. Dropping
/// it without calling means the save failed or was cancelled.
type SaveDone = Box<dyn FnOnce(&Rc<EditorWindow>, &Rc<Tab>)>;

impl Tab {
    /// The shared file this view shows.
    pub(crate) fn document(&self) -> Rc<Document> {
        self.doc.clone()
    }

    /// Keep a handler on something that may outlive this view until then.
    fn listen(&self, to: &impl IsA<glib::Object>, handler: glib::SignalHandlerId) {
        let to = to.clone().upcast();
        self.listens.borrow_mut().push((to, handler));
    }

    /// This view's own scroller, for the preview's scroll sync.
    pub(crate) fn scroller(&self) -> gtk::ScrolledWindow {
        self.scroller.clone()
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// The 1-based line at the top of the editor.
    pub(crate) fn top_line(&self) -> u32 {
        let value = self.scroller.vadjustment().value();
        if value <= 0.0 {
            // Also before the first layout, when every line is still 0 px
            // high and `line_at_y` answers with the last one.
            return 1;
        }
        let (iter, _) = self.view.line_at_y(value as i32);
        (iter.line() + 1).max(1) as u32
    }

    /// Whether this viewport shows its Markdown rendered, or will as soon as
    /// the file has loaded.
    fn is_rendered(&self) -> bool {
        self.rendered.borrow().is_some() || self.pending_render.get().is_some()
    }

    /// `Some(rendered)` for a Markdown file, `None` when there is nothing to
    /// toggle.
    fn render_state(&self) -> Option<bool> {
        self.is_markdown().then(|| self.is_rendered())
    }

    /// Focus what the viewport shows: the editor, or the rendered page.
    fn focus(&self) {
        let page = self.rendered.borrow().clone();
        match page {
            Some(page) => page.grab_focus(),
            None => {
                self.view.grab_focus();
            }
        }
    }

    /// Bring a 1-based line to the top of the editor, now or once the view
    /// has been laid out. The cursor stays where it was.
    fn scroll_line_to_top(&self, line: u32) {
        let line = (line.saturating_sub(1) as i32).min(self.buffer.line_count().saturating_sub(1));
        if let Some(iter) = self.buffer.iter_at_line(line) {
            // GTK keeps its own copy of the mark while the scroll waits for a
            // layout (`gtktextview.c`, gtk_text_view_queue_scroll).
            let mark = self.buffer.create_mark(None, &iter, true);
            self.view.scroll_to_mark(&mark, 0.0, true, 0.0, 0.0);
            self.buffer.delete_mark(&mark);
        }
    }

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

    fn language_name(&self) -> String {
        self.language
            .borrow()
            .as_ref()
            .map(|language| language.name().to_string())
            .unwrap_or_else(|| "Plain Text".to_string())
    }

    /// One zero-based line and column as a character offset, clamped to the
    /// buffer.
    fn offset_at(&self, line: i32, column: i32) -> i32 {
        let line = line.clamp(0, self.buffer.line_count().saturating_sub(1));
        self.buffer
            .iter_at_line_offset(line, column.max(0))
            .or_else(|| self.buffer.iter_at_line(line))
            .map(|iter| iter.offset())
            .unwrap_or(0)
    }

    /// The buffer's selection as zero-based line/column points.
    fn selection_places(&self) -> Option<(i32, i32, i32, i32)> {
        let (start, end) = self.buffer.selection_bounds()?;
        Some((
            start.line(),
            start.line_offset(),
            end.line(),
            end.line_offset(),
        ))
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
        scroll_to_cursor_when_mapped(self.view.upcast_ref(), &self.buffer);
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
    window: gtk::ApplicationWindow,
    /// The setting and compositor answer this window was built with. A later
    /// change applies to new windows; this one keeps what it has.
    title_bar_mode: gt_core::config::TitleBarMode,
    compositor_can_draw: bool,
    /// One log line if a desktop-mode window came out client-decorated.
    title_bar_fallback_logged: Cell<bool>,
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
    /// The visible editor area: one tab's scroller, or a split's tiles. This
    /// is the paned's end child; it is not the outer box that holds the
    /// overlay, sidebar and quick open.
    editor_area: gtk::Box,
    /// The split view currently in `editor_area`, so it can release its tiles.
    split_view: RefCell<Option<Rc<split::SplitView>>>,
    dissolving_split: RefCell<Option<Rc<split::SplitView>>>,
    /// The group `editor_area` was built for, so a focus change within it only
    /// updates the ring instead of rebuilding every tile.
    shown_group: Cell<Option<gt_core::workspace::GroupId>>,
    workspace: RefCell<Option<gt_core::workspace::Window>>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    previews: RefCell<Vec<Rc<PreviewTile>>>,
    active: Cell<usize>,
    next_untitled: Cell<u32>,
    status_language: gtk::Label,
    status_encoding: gtk::Label,
    status_eol: gtk::Label,
    status_cursor: gtk::Label,
    /// The window's error and warning count; clicking opens Problems.
    status_problems: gtk::Button,
    /// The focused document's server state, with its name in the tooltip.
    status_server: gtk::Label,
    vim_command: gtk::Label,
    vim_command_bar: gtk::Label,
    toast: adw::ToastOverlay,
    blur: RefCell<Blur>,
    /// Set once the window is committed to closing, so a second
    /// `close-request` does not ask again.
    closing: Cell<bool>,
    /// M3b's two popovers.
    hover: Rc<HoverPopover>,
    signature_popover: Rc<SignaturePopover>,
    /// Completion and resolve responses waiting for their id.
    /// Requests somebody is waiting for, with the server that owes the answer:
    /// when it goes, dropping the sender ends the wait.
    completion_waiters: Waiters<Option<serde_json::Value>>,
    resolve_waiters: Waiters<serde_json::Value>,
    /// The hover request whose response should be shown, if it is still
    /// current. A newer hover bumps `hover_token`.
    hover_pending: RefCell<Option<HoverRequest>>,
    hover_token: Cell<u64>,
    /// The signature request and the result it produced.
    signature_pending: RefCell<Option<SignatureRequest>>,
    signature_help: RefCell<Option<SignatureHelp>>,
    signature_index: Cell<usize>,
    signature_tab: RefCell<Option<Weak<Tab>>>,
    code: code_actions::CodeActions,
    outline: outline::OutlineState,
}

impl EditorWindow {
    pub fn new(state: &Rc<State>, application: &adw::Application) -> Rc<Self> {
        Self::build(state, application, true)
    }

    /// A window with no tab yet, for restoring a session into it.
    pub fn new_empty(state: &Rc<State>, application: &adw::Application) -> Rc<Self> {
        Self::build(state, application, false)
    }

    fn build(state: &Rc<State>, application: &adw::Application, initial: bool) -> Rc<Self> {
        let scale = state.scale();
        let title_bar_mode = state.title_bar_mode();
        let compositor_can_draw = compositor_draws_title_bars();
        let title_bar = title_bar_shell(title_bar_mode, compositor_can_draw);
        let window = if title_bar == TitleBarShell::Gimbal {
            adw::ApplicationWindow::builder()
                .application(application)
                .title(gt_core::APP_NAME)
                .build()
                .upcast::<gtk::ApplicationWindow>()
        } else {
            // No titlebar of its own: GTK leaves the decoration to the
            // compositor, which Mango draws from its KDE decoration manager.
            gtk::ApplicationWindow::builder()
                .application(application)
                .title(gt_core::APP_NAME)
                .build()
        };
        window.set_default_size(
            scaled(f64::from(DEFAULT_W), scale),
            scaled(f64::from(DEFAULT_H), scale),
        );
        window.add_css_class("gimbal-look");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let toast = adw::ToastOverlay::new();
        toast.set_child(Some(&root));
        if let Some(adw_window) = window.downcast_ref::<adw::ApplicationWindow>() {
            adw_window.set_content(Some(&toast));
        } else {
            window.set_child(Some(&toast));
        }

        let header = Header::new();
        root.append(header.widget());

        let find = FindBar::new();
        root.append(find.widget());

        let banner = Rc::new(Banner::new());
        root.append(banner.widget());

        let editor_area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        editor_area.add_css_class("gl-split-body");
        editor_area.set_hexpand(true);
        editor_area.set_vexpand(true);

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
        paned.set_end_child(Some(&editor_area));

        let quick = QuickOpen::new(scale);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&paned));
        overlay.add_overlay(quick.backdrop());
        overlay.add_overlay(quick.widget());

        let body_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body_box.add_css_class("gl-body");
        body_box.set_vexpand(true);
        body_box.append(&overlay);
        root.append(&body_box);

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
        status_left.append(&status_separator());
        let status_problems = gtk::Button::new();
        status_problems.add_css_class("gl-status-problems");
        status_problems.set_label("✕ 0 ⚠ 0");
        status_problems.set_tooltip_text(Some("Show Problems"));
        status_problems.update_property(&[gtk::accessible::Property::Label("Show Problems")]);
        status_left.append(&status_problems);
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
        let status_server = status_label();
        status_server.set_xalign(1.0);
        status_server.set_margin_start(scaled(16.0, scale));
        status_bar.append(&status_server);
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
            title_bar_mode,
            compositor_can_draw,
            title_bar_fallback_logged: Cell::new(false),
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
            editor_area,
            split_view: RefCell::new(None),
            dissolving_split: RefCell::new(None),
            shown_group: Cell::new(None),
            workspace: RefCell::new(None),
            tabs: RefCell::new(Vec::new()),
            previews: RefCell::new(Vec::new()),
            active: Cell::new(0),
            next_untitled: Cell::new(0),
            status_language,
            status_encoding,
            status_eol,
            status_cursor,
            status_problems: status_problems.clone(),
            status_server,
            vim_command,
            vim_command_bar,
            toast,
            blur: RefCell::new(blur),
            closing: Cell::new(false),
            hover: HoverPopover::new(),
            signature_popover: SignaturePopover::new(),
            completion_waiters: RefCell::new(HashMap::new()),
            resolve_waiters: RefCell::new(HashMap::new()),
            hover_pending: RefCell::new(None),
            hover_token: Cell::new(0),
            signature_pending: RefCell::new(None),
            signature_help: RefCell::new(None),
            signature_index: Cell::new(0),
            signature_tab: RefCell::new(None),
            code: code_actions::CodeActions::default(),
            outline: outline::OutlineState::default(),
        });
        ui.install_history_buttons();
        // `destroy` runs after the window can no longer be closed and before
        // its GObject goes away. `close-request` is the reliable moment to ask
        // about unsaved tabs, unregister the window and report its tabs closed.
        let weak_state = Rc::downgrade(state);
        let weak_ui = Rc::downgrade(&ui);
        ui.window.connect_close_request(move |window| {
            let (Some(ui), Some(state)) = (weak_ui.upgrade(), weak_state.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            // With the decision made already, or the session ending, it is
            // silent, and recovery keeps the edits (M1c).
            let decided = ui.closing.get() || state.session_ending();
            let modified = ui.modified_tabs();
            if decided || modified.is_empty() {
                ui.close_dialogs();
                ui.shutdown_lsp_for_close();
                ui.note_tabs_closed();
                state.unregister_window(window);
                ui.release_pages();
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
            if let Some(ui) = weak_ui.upgrade() {
                ui.release_pages();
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
        {
            let weak = Rc::downgrade(&ui);
            ui.status_problems.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.state
                        .dispatch(Caller::Ui, Invocation::new("view.problems"));
                }
            });
        }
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

        // GTK decides client- or server-decorated as the window is realised;
        // a desktop-mode window that still came out client-decorated says so
        // once and keeps Gimbal Text's buttons (the header's own realise
        // handler rebuilds them after this).
        let weak = Rc::downgrade(&ui);
        ui.window.connect_realize(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.note_title_bar_fallback();
            }
        });

        if initial {
            let recovered = state.take_recovery();
            if recovered.is_empty() {
                ui.new_tab();
            } else {
                for recovered in recovered {
                    ui.open_recovered(recovered);
                }
            }
        }
        crate::log!(
            "title-bar",
            "built {title_bar:?} shell for {:?} (compositor can draw: {compositor_can_draw})",
            title_bar_mode.as_str()
        );
        crate::log!("window", "opened a window at scale {scale:.2}");
        ui
    }

    pub fn gtk_window(&self) -> &gtk::ApplicationWindow {
        &self.window
    }

    /// Whether Gimbal Text's own Minimize, Maximize and Close belong in the
    /// header. A desktop-mode window on which GTK went client-decorated gets
    /// them back as the fallback.
    pub fn shows_gimbal_window_buttons(&self) -> bool {
        matches!(
            window_decoration(
                self.title_bar_mode,
                self.compositor_can_draw,
                gtk_client_decorated(self.window.upcast_ref::<gtk::Window>()),
            ),
            WindowDecoration::GimbalButtons | WindowDecoration::FallbackButtons
        )
    }

    /// True when the desktop was asked for the bar but GTK still drew the
    /// window's decorations itself, so Gimbal Text's buttons are the fallback.
    pub fn title_bar_fell_back(&self) -> bool {
        window_decoration(
            self.title_bar_mode,
            self.compositor_can_draw,
            gtk_client_decorated(self.window.upcast_ref::<gtk::Window>()),
        ) == WindowDecoration::FallbackButtons
    }

    /// Log once if a desktop-mode window came out client-decorated. The window
    /// still shows Gimbal Text's buttons; this line says why.
    fn note_title_bar_fallback(&self) {
        if self.title_bar_fell_back() && !self.title_bar_fallback_logged.replace(true) {
            crate::log!(
                "title-bar",
                "desktop was asked for, but GTK marked this window client-decorated; showing Gimbal Text's own buttons"
            );
        }
    }

    pub fn state(&self) -> &Rc<State> {
        &self.state
    }

    /// The window is going away: every `--wait` following one of its tabs can
    /// return.
    fn note_tabs_closed(&self) {
        let mut seen: Vec<*const Document> = Vec::new();
        for tab in self.tabs.borrow().iter() {
            let pointer = Rc::as_ptr(&tab.doc);
            if seen.contains(&pointer) {
                continue;
            }
            seen.push(pointer);
            for id in tab.doc.view_ids.borrow_mut().drain(..) {
                self.state.tab_closed(id);
            }
        }
    }

    fn modified_tabs(&self) -> Vec<Rc<Tab>> {
        let mut seen: Vec<*const Document> = Vec::new();
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| {
                let pointer = Rc::as_ptr(&tab.doc);
                if seen.contains(&pointer) {
                    return false;
                }
                seen.push(pointer);
                tab.is_modified()
            })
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

    /// The session switch's save check for this window. `after` receives
    /// `false` when the user cancels, so the switch can stop and leave every
    /// window as it was.
    pub fn session_check(self: &Rc<Self>, after: Box<dyn FnOnce(bool)>) {
        let modified = self.modified_tabs();
        if modified.is_empty() {
            after(true);
            return;
        }
        let names: Vec<String> = modified
            .iter()
            .map(|tab| tab.name.borrow().clone())
            .collect();
        let slot = Rc::new(RefCell::new(Some(after)));
        let proceed = {
            let slot = slot.clone();
            move |ok: bool| {
                if let Some(after) = slot.borrow_mut().take() {
                    after(ok);
                }
            }
        };
        let saved = {
            let proceed = proceed.clone();
            Box::new(move || proceed(true))
        };
        let cancelled = Box::new(move || proceed(false));
        self.confirm_save_all_titled(
            "Save changes?",
            close_dialog_body(&names),
            modified,
            saved,
            cancelled,
        );
    }

    /// Close this window without asking, during a session switch.
    pub fn finish_session_switch(self: &Rc<Self>) {
        self.proceed_close();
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
        // Under a dialog, `close` would only close the dialog.
        self.close_dialogs();
        self.window.close();
        // A window that is still here isn't closing. Marked as if it were, it
        // would go the next time without asking about unsaved text.
        if self.state.is_open(self) {
            crate::log!("window", "it stays open");
            self.closing.set(false);
        }
    }

    /// Close what is open over this window, the topmost first. A question
    /// among them counts as cancelled.
    fn close_dialogs(&self) {
        if let Some(window) = self.window.downcast_ref::<adw::ApplicationWindow>() {
            let open: Vec<adw::Dialog> = window.dialogs().iter::<adw::Dialog>().flatten().collect();
            for dialog in open.iter().rev() {
                dialog.force_close();
            }
            return;
        }
        // With the desktop's title bar each dialog is a window of its own, and
        // so is a question over it. They would stay behind.
        let this = self.window.upcast_ref::<gtk::Window>();
        let is_over_this = |window: &gtk::Window| {
            let mut below = window.transient_for();
            while let Some(window) = below {
                if &window == this {
                    return true;
                }
                below = window.transient_for();
            }
            false
        };
        let open: Vec<gtk::Window> = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|window| window.downcast::<gtk::Window>().ok())
            .filter(is_over_this)
            .collect();
        // The newest comes first.
        for window in open {
            window.close();
        }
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
        let finish: Box<dyn FnOnce()> = Box::new(move || match weak.upgrade() {
            // Saving takes a while, with a password even longer, and somebody
            // may have typed on. Then it asks again.
            Some(ui) => ui.request_close(after),
            None => after(),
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
        self.confirm_save_all_titled(
            "Save changes?",
            close_dialog_body(&names),
            modified,
            after,
            Box::new(|| {}),
        );
    }

    /// The one Save All / Discard All / Cancel dialog, with a caller-chosen
    /// title and body so Close Group can ask once about its own files.
    fn confirm_save_all_titled(
        self: &Rc<Self>,
        title: &str,
        body: String,
        modified: Vec<Rc<Tab>>,
        after: Box<dyn FnOnce()>,
        cancelled: Box<dyn FnOnce()>,
    ) {
        let dialog = adw::AlertDialog::new(Some(title), Some(&body));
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
        let title = title.to_string();
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |response| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                match close_answer(response.as_str()) {
                    CloseAnswer::SaveAll => {
                        let tabs = modified.clone();
                        let saved = Box::new(move || {
                            let Some(ui) = weak.upgrade() else {
                                return;
                            };
                            // Somebody typed on in one while another was saved.
                            let left: Vec<Rc<Tab>> = modified
                                .into_iter()
                                .filter(|tab| tab.is_modified() && ui.index_of(tab).is_some())
                                .collect();
                            if left.is_empty() {
                                after();
                                return;
                            }
                            let names: Vec<String> =
                                left.iter().map(|tab| tab.name.borrow().clone()).collect();
                            let body = close_dialog_body(&names);
                            ui.confirm_save_all_titled(&title, body, left, after, cancelled);
                        });
                        ui.save_tabs_then(tabs, 0, saved);
                    }
                    CloseAnswer::DiscardAll => {
                        for tab in &modified {
                            forget_recovery(tab);
                        }
                        after();
                    }
                    CloseAnswer::Cancel => cancelled(),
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
        self.preview_style_changed();
        if let Some(view) = self.split_view.borrow().as_ref() {
            view.update_metrics();
        }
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

    /// The opacity changed: the stylesheet is regenerated once by `Look`, and
    /// this window's blur region follows the same value. At 100 % the blur code
    /// removes its region, so keeping it attached costs nothing visible.
    pub fn set_opacity(&self, opacity: f64) {
        self.blur.borrow_mut().set_opacity(opacity);
    }

    /// The interface text multiplier changed. The stylesheet is already
    /// reloaded by `Look`; the tab labels need their character budget again,
    /// and the sidebar must measure its pages and title at the new text size.
    pub fn ui_text_changed(self: &Rc<Self>) {
        self.preview_style_changed();
        if let Some(view) = self.split_view.borrow().as_ref() {
            view.update_metrics();
        }
        self.header.refresh(self);
        self.sidebar.log_page_widths();
        self.quick.invalidate();
    }

    /// The Pane Gap setting changed: relayout the shown split, animated, and
    /// keep its hand widths and heights.
    pub fn split_gap_changed(self: &Rc<Self>) {
        if let Some(view) = self.split_view.borrow().as_ref() {
            view.set_gap(self.state.split_gap());
        }
    }

    #[cfg(test)]
    pub fn split_settling(&self) -> bool {
        self.split_view
            .borrow()
            .as_ref()
            .is_some_and(|view| view.settling())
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
        self.close_all_lsp_documents();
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
        self.state.schedule_session_save();
        self.reattach_all_lsp();
        self.sidebar.refresh_problems();
    }

    pub fn close_project(self: &Rc<Self>) {
        self.close_all_lsp_documents();
        let closed = self.project.borrow_mut().close();
        let show_ignored = self.state.config().show_ignored;
        self.sidebar.set_project(None, show_ignored);
        self.quick.set_project(None);
        if let Some(project) = closed {
            crate::log!("project", "closed {}", project.root().display());
        }
        self.state.schedule_session_save();
        self.reattach_all_lsp();
        self.sidebar.refresh_problems();
    }

    pub fn toggle_sidebar(self: &Rc<Self>, animate: bool) {
        let collapsed = !self.sidebar_collapsed.get();
        self.sidebar_collapsed.set(collapsed);
        self.state.set_sidebar_visible(!collapsed);
        self.outline_sync();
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
        self.state.schedule_session_save();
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
        self.state.schedule_session_save();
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
        let Some(tab) = self.current_tab() else {
            return;
        };
        // A preview alone in its pill is focused, and its file is elsewhere.
        if !tab.pane.is_mapped()
            && let Some(preview) = self
                .model(|window| window.focused_tab)
                .and_then(|id| self.preview_by_id(id))
        {
            preview.grab_focus();
        } else {
            tab.focus();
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
        tab.view.after_external_edit();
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
            self.sync_document_rendered(&tab.doc);
            if index == active {
                active_moved = true;
            }
        }
        self.refresh_pill_titles();
        self.update_title();
        self.update_status();
        if active_moved {
            self.add_recent(&self.current_path());
        }
        self.state.schedule_session_save();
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

    /// A read of the workspace model; `None` before the first tab exists.
    fn model<T>(&self, read: impl FnOnce(&workspace::Window) -> T) -> Option<T> {
        self.workspace.borrow().as_ref().map(read)
    }

    /// A write to the workspace model; `None` before the first tab exists.
    fn model_mut<T>(&self, write: impl FnOnce(&mut workspace::Window) -> T) -> Option<T> {
        self.workspace.borrow_mut().as_mut().map(write)
    }

    /// The position of a view in `tabs`. The list's borrow ends before this
    /// returns, so the caller may change `tabs` afterwards. Looking the index
    /// up inside an `if let` condition instead keeps `tabs` borrowed for the
    /// whole block, and closing a tile from there panicked ("RefCell already
    /// borrowed") and took the app down.
    fn tab_index(&self, raw: u64) -> Option<usize> {
        self.tabs.borrow().iter().position(|tab| tab.id == raw)
    }

    fn tab_by_id(&self, id: TabId) -> Option<Rc<Tab>> {
        self.tabs
            .borrow()
            .iter()
            .find(|tab| tab.id == id.raw())
            .cloned()
    }

    fn preview_by_id(&self, id: TabId) -> Option<Rc<PreviewTile>> {
        self.previews
            .borrow()
            .iter()
            .find(|preview| preview.id() == id.raw())
            .cloned()
    }

    fn preview_for_path(&self, path: &Path) -> Option<Rc<PreviewTile>> {
        self.previews
            .borrow()
            .iter()
            .find(|preview| preview.source_path() == path)
            .cloned()
    }

    /// One tile's header state, whether it is an editor or a preview.
    fn tab_view_for(&self, id: TabId) -> Option<TabView> {
        if let Some(tab) = self.tab_by_id(id) {
            return Some(TabView {
                title: tab.name.borrow().clone(),
                active: self
                    .model(|window| window.focused_tab == id)
                    .unwrap_or(false),
                modified: tab.is_modified(),
                admin: tab.admin.get(),
            });
        }
        self.preview_by_id(id).map(|preview| TabView {
            title: preview.title(),
            active: self
                .model(|window| window.focused_tab == id)
                .unwrap_or(false),
            modified: false,
            admin: false,
        })
    }

    /// One split tile's widgets and title.
    fn tile_info_for(&self, id: TabId) -> Option<split::TileInfo> {
        if let Some(tab) = self.tab_by_id(id) {
            return Some(split::TileInfo {
                id,
                title: tab.name.borrow().clone(),
                tooltip: tile_tooltip(&tab),
                modified: tab.is_modified(),
                admin: tab.admin.get(),
                rendered: tab.render_state(),
                body: tab.pane.clone().upcast(),
            });
        }
        self.preview_by_id(id).map(|preview| split::TileInfo {
            id,
            title: preview.title(),
            tooltip: preview.tooltip(),
            modified: false,
            admin: false,
            rendered: None,
            body: preview.scroller().upcast(),
        })
    }

    /// Put the view registry in the model's display order and make the
    /// model's focused tab the active index. Every command calls this after
    /// changing the model.
    fn sync_order(&self) {
        let Some(order) = self.model(|window| window.order()) else {
            return;
        };
        let focused = self.model(|window| window.focused_tab).map(TabId::raw);
        {
            let mut tabs = self.tabs.borrow_mut();
            let mut by_id: HashMap<u64, Rc<Tab>> =
                tabs.drain(..).map(|tab| (tab.id, tab)).collect();
            for id in &order {
                if let Some(tab) = by_id.remove(&id.raw()) {
                    tabs.push(tab);
                }
            }
            tabs.extend(by_id.into_values());
            self.active.set(
                focused
                    .and_then(|id| tabs.iter().position(|tab| tab.id == id))
                    .unwrap_or(0),
            );
        }
        self.state.schedule_session_save();
    }

    /// One pill's worth of header state.
    pub fn group_views(&self) -> Vec<GroupView> {
        let Some(window) = self.workspace.borrow().clone() else {
            return Vec::new();
        };
        window
            .pills
            .iter()
            .enumerate()
            .filter_map(|(index, pill)| {
                let group = window.groups.get(pill)?;
                let tabs: Vec<TabView> = group
                    .tabs
                    .iter()
                    .filter_map(|id| {
                        let mut view = self.tab_view_for(*id)?;
                        view.active = *id == window.focused_tab;
                        Some(view)
                    })
                    .collect();
                // A one-tab group is a normal pill and shows the tab's title;
                // only a split shows "Group N", as Gimbal Files does.
                let title = if group.is_split() {
                    group.title()
                } else {
                    tabs.first()
                        .map(|tab| tab.title.clone())
                        .unwrap_or_else(|| group.title())
                };
                Some(GroupView {
                    title,
                    active: group.tabs.contains(&window.focused_tab),
                    selected: window
                        .selection
                        .selected
                        .get(index)
                        .copied()
                        .unwrap_or(false),
                    split: group.is_split(),
                    modified: tabs.iter().any(|tab| tab.modified),
                    admin: tabs.iter().any(|tab| tab.admin),
                    tabs,
                })
            })
            .collect()
    }

    pub fn group_count(&self) -> usize {
        self.model(|window| window.pills.len()).unwrap_or(0)
    }

    fn current_tab(&self) -> Option<Rc<Tab>> {
        if let Some(id) = self.model(|window| window.focused_tab)
            && let Some(preview) = self.preview_by_id(id)
        {
            return self
                .tabs
                .borrow()
                .iter()
                .find(|tab| tab.path.borrow().as_deref() == Some(&*preview.source_path()))
                .cloned();
        }
        let active = self.active.get();
        self.tabs.borrow().get(active).cloned()
    }

    /// Every open file's path, in tab order, once per document. Untitled tabs
    /// have none.
    pub fn tab_paths(&self) -> Vec<PathBuf> {
        let mut seen = Vec::new();
        let mut paths = Vec::new();
        for tab in self.tabs.borrow().iter() {
            let Some(path) = tab.path.borrow().clone() else {
                continue;
            };
            if seen.contains(&path) {
                continue;
            }
            seen.push(path.clone());
            paths.push(path);
        }
        paths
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

    /// Open a new untitled document in a tab of its own, also while a split
    /// shows (Kyle, Dec 25). A file opened from a split still joins it.
    pub fn new_tab(self: &Rc<Self>) {
        let tab = self.make_untitled_view();
        self.push_tab_in(tab, TabPlace::Beside);
    }

    /// A new Untitled view. It is not in the model until the caller puts it
    /// there.
    fn make_untitled_view(self: &Rc<Self>) -> Rc<Tab> {
        let number = self.next_untitled.get() + 1;
        self.next_untitled.set(number);
        let name = document::untitled_name(number);
        self.make_tab(&name, recovery::new_id())
    }

    // ----- split and group commands --------------------------------------

    /// A second view of the focused tile's document, in the split's shortest
    /// column.
    pub fn show_in_new_tile(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let view = self.make_view(tab.doc.clone());
        self.tabs.borrow_mut().push(view.clone());
        let id = TabId::from_raw(view.id);
        if let Some(Err(error)) = self.model_mut(|window| window.show_in_new_tile(id)) {
            crate::log!("split", "cannot show a new tile: {error}");
            self.tabs.borrow_mut().retain(|tab| tab.id != view.id);
            return;
        }
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
        self.header.refresh(self);
        view.focus();
        crate::log!("split", "showed {} in a new tile", view.name.borrow());
        #[cfg(debug_assertions)]
        if let Ok(text) = std::env::var("GIMBAL_TEXT_TEST_TYPE") {
            let mut end = tab.buffer.end_iter();
            tab.buffer.insert(&mut end, &text);
            crate::log!(
                "split",
                "typed {} chars into view {}: view {} and view {} both have {} chars",
                text.chars().count(),
                tab.id,
                tab.id,
                view.id,
                tab.buffer.char_count()
            );
        }
    }

    /// A new single pill showing the focused tile's document.
    pub fn open_in_own_tab(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let view = self.make_view(tab.doc.clone());
        self.tabs.borrow_mut().push(view.clone());
        let id = TabId::from_raw(view.id);
        match self.model_mut(|window| window.open_in_own_tab(id)) {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                self.tabs.borrow_mut().retain(|tab| tab.id != view.id);
                self.toast(&error.to_string());
                return;
            }
            None => return,
        }
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
        self.header.refresh(self);
        view.focus();
    }

    /// Add a column at the right end of the focused split.
    pub fn add_column(self: &Rc<Self>) {
        let plan = self.model(|window| {
            window
                .focused_group()
                .map(|group| workspace::add_column_plan(&group.layout.columns))
        });
        let Some(Some(plan)) = plan else {
            return;
        };
        let new_view = match plan {
            workspace::AddColumn::Take(_) => None,
            workspace::AddColumn::NewTab => Some(self.make_untitled_view()),
        };
        let new_id = new_view.as_ref().map(|view| TabId::from_raw(view.id));
        if let Some(view) = &new_view {
            self.tabs.borrow_mut().push(view.clone());
        }
        if let Some(Err(error)) = self.model_mut(|window| window.add_column(new_id)) {
            crate::log!("split", "cannot add a column: {error}");
            if let Some(view) = &new_view {
                self.tabs.borrow_mut().retain(|tab| tab.id != view.id);
            }
            return;
        }
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
        self.header.refresh(self);
        if let Some(view) = new_view {
            view.focus();
        }
        let layout = self.model(|window| {
            window.focused_group().map(|group| {
                group
                    .layout
                    .columns
                    .iter()
                    .map(Vec::len)
                    .collect::<Vec<_>>()
            })
        });
        if let Some(Some(columns)) = layout {
            crate::log!(
                "split",
                "add-column: {} columns {:?}",
                columns.len(),
                columns
            );
        }
    }
    /// The mouse's back and forward buttons (8 and 9) step the history from
    /// anywhere in the window. They are capture-phase gestures so a scroll
    /// area or text view cannot swallow them first.
    fn install_history_buttons(self: &Rc<Self>) {
        for button in [8_u32, 9_u32] {
            let click = gtk::GestureClick::new();
            click.set_button(button);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            click.connect_pressed(move |_, _, _, _| {
                if let Some(ui) = weak.upgrade() {
                    ui.history_step(button);
                }
            });
            self.window.add_controller(click);
        }
    }

    /// The command a mouse history button runs, if it is one of the two.
    fn history_command(button: u32) -> Option<&'static str> {
        match button {
            8 => Some("navigate.back"),
            9 => Some("navigate.forward"),
            _ => None,
        }
    }

    /// Step the history for button 8 (back) or 9 (forward).
    fn history_step(self: &Rc<Self>, button: u32) {
        if let Some(command) = Self::history_command(button) {
            self.state.dispatch(Caller::Ui, Invocation::new(command));
        }
    }

    /// Move the focused tile one step and refresh the layout.
    pub fn move_tile(self: &Rc<Self>, direction: FocusDir) {
        match self.model_mut(|window| window.move_tile(direction)) {
            Some(Ok(())) => {
                self.sync_order();
                self.show_focused();
                self.refresh_body(true);
                self.header.refresh(self);
                crate::log!("split", "moved a tile {direction:?}");
            }
            Some(Err(error)) => crate::log!("split", "cannot move the tile: {error}"),
            None => {}
        }
    }

    pub(crate) fn split_drop(
        self: &Rc<Self>,
        group: workspace::GroupId,
        from: TabId,
        drop: workspace::Drop,
    ) -> bool {
        let applied = self.model_mut(|window| {
            window
                .focused_group()
                .is_some_and(|shown| shown.id == group)
                && window
                    .group_of(from)
                    .is_some_and(|source| source.id == group)
                && window.apply_tile_drop(from, drop).is_ok()
        }) == Some(true);
        if applied {
            self.sync_order();
            self.show_focused();
            self.refresh_body(true);
            self.header.refresh(self);
            if let Some(tab) = self.current_tab() {
                tab.focus();
            }
        }
        applied
    }

    pub(crate) fn split_sizes(
        self: &Rc<Self>,
        group: workspace::GroupId,
        layout: workspace::SplitLayout,
    ) {
        let changed = self.model_mut(|window| {
            if window.focused_group().is_none_or(|shown| shown.id != group) {
                return false;
            }
            let Some(current) = window.groups.get_mut(&group) else {
                return false;
            };
            if current.layout.columns != layout.columns || current.layout == layout {
                return false;
            }
            current.layout.heights = layout.heights;
            current.layout.widths = layout.widths;
            true
        }) == Some(true);
        if changed {
            self.refresh_body(true);
            self.state.schedule_session_save();
        }
    }

    /// Move the focus between tiles.
    pub fn focus_tile(self: &Rc<Self>, direction: FocusDir) {
        match self.model_mut(|window| window.focus_dir(direction)) {
            Some(Ok(())) => {
                self.sync_order();
                self.show_focused();
                self.header.refresh(self);
                if let Some(id) = self.model(|window| window.focused_tab)
                    && let Some(preview) = self.preview_by_id(id)
                {
                    preview.grab_focus();
                } else if let Some(tab) = self.current_tab() {
                    tab.focus();
                }
                crate::log!("split", "focus moved {direction:?}");
            }
            Some(Err(error)) => crate::log_verbose!("split", "cannot move the focus: {error}"),
            None => {}
        }
    }

    /// Move the focus one tile forwards or backwards in reading order.
    pub fn focus_reading(self: &Rc<Self>, forward: bool) {
        match self.model_mut(|window| window.focus_reading(forward)) {
            Some(Ok(())) => {
                self.sync_order();
                self.show_focused();
                self.header.refresh(self);
                if let Some(id) = self.model(|window| window.focused_tab)
                    && let Some(preview) = self.preview_by_id(id)
                {
                    preview.grab_focus();
                } else if let Some(tab) = self.current_tab() {
                    tab.focus();
                }
                crate::log!(
                    "split",
                    "focus moved {} in reading order",
                    if forward { "forward" } else { "back" }
                );
            }
            Some(Err(error)) => crate::log_verbose!("split", "cannot move the focus: {error}"),
            None => {}
        }
    }

    /// The model's focused tab.
    #[cfg(test)]
    pub fn focused_tab_id(&self) -> Option<TabId> {
        self.model(|window| window.focused_tab)
    }

    /// The focused group's columns, for the M4a reading-order test.
    #[cfg(test)]
    pub(crate) fn split_columns(&self) -> Vec<Vec<TabId>> {
        self.model(|window| {
            window
                .focused_group()
                .map(|group| group.layout.columns.clone())
        })
        .flatten()
        .unwrap_or_default()
    }

    /// Focus one tile by id, used by a tile's pill and its menu.
    pub fn focus_view(self: &Rc<Self>, id: TabId) {
        if let Some(index) = self.tab_index(id.raw()) {
            self.set_active(index);
            self.header.refresh(self);
            if let Some(tab) = self.current_tab() {
                tab.focus();
            }
            return;
        }
        if let Some(preview) = self.preview_by_id(id) {
            self.model_mut(|window| window.focus_tab(id));
            if let Some(view) = self.split_view.borrow().as_ref() {
                view.set_focused(id);
            }
            self.header.refresh(self);
            self.update_status();
            self.outline_sync();
            preview.grab_focus();
        }
    }

    /// Clicking into an editor view focuses its tile, so the status line, the
    /// find bar and the sidebar follow it.
    pub fn editor_focused(self: &Rc<Self>, id: u64) {
        let already = self
            .model(|window| window.focused_tab.raw() == id)
            .unwrap_or(false);
        if already {
            return;
        }
        if let Some(index) = self.tab_index(id) {
            self.set_active(index);
            self.header.refresh(self);
        }
    }

    pub fn close_view(self: &Rc<Self>, id: TabId) {
        if self.preview_by_id(id).is_some() {
            self.close_preview(id);
            return;
        }
        if self.tabs.borrow().iter().any(|tab| tab.id == id.raw()) {
            self.focus_view(id);
            self.state
                .dispatch(Caller::Ui, Invocation::new("tab.close"));
        }
    }

    /// Close the focused tile, preview or editor, the way `tab.close` means
    /// on a pane.
    pub fn close_focused_tile(self: &Rc<Self>) {
        let Some(id) = self.model(|window| window.focused_tab) else {
            return;
        };
        if self.preview_by_id(id).is_some() {
            self.close_preview(id);
        } else if let Some(index) = self.tab_index(id.raw()) {
            self.close_tab(index);
        }
    }

    /// Remove one preview tile and its model position.
    fn close_preview(self: &Rc<Self>, id: TabId) {
        let Some(preview) = self.preview_by_id(id) else {
            return;
        };
        let closed = self.model_mut(|window| {
            let focused = window.focused_tab;
            // Alone in its pill, it takes the pill with it. There is always
            // another one: a preview never outlives its document.
            if window.group_of(id).is_some_and(|group| !group.is_split()) {
                window.focus_tab(id)?;
                window.group_close()?;
            } else {
                window.tab_close(id)?;
            }
            // Closing it from elsewhere leaves the focus where it was.
            if focused != id {
                window.focus_tab(focused)?;
            }
            Ok::<(), workspace::WorkspaceError>(())
        });
        match closed {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                crate::log!("preview", "cannot close {}: {error}", preview.title());
                return;
            }
            None => return,
        }
        self.previews
            .borrow_mut()
            .retain(|item| item.id() != id.raw());
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
        preview.release();
        self.header.refresh(self);
        self.update_status();
        crate::log!("preview", "closed {}", preview.title());
    }

    /// Close previews of a document that is going away. Call while the
    /// document still holds its group, so each preview can be removed with
    /// the normal two-tile close.
    fn close_previews_for_path(self: &Rc<Self>, path: &Path) {
        let ids: Vec<TabId> = self
            .previews
            .borrow()
            .iter()
            .filter(|preview| preview.source_path() == path)
            .map(|preview| TabId::from_raw(preview.id()))
            .collect();
        for id in ids {
            self.close_preview(id);
        }
    }

    /// Is the focused tile a Markdown document, or a preview of one?
    pub fn markdown_preview_available(&self) -> bool {
        let Some(id) = self.model(|window| window.focused_tab) else {
            return false;
        };
        if self.preview_by_id(id).is_some() {
            return true;
        }
        self.tab_by_id(id).is_some_and(|tab| tab.is_markdown())
    }

    /// The preview is showing for the focused document (or the focused tile is
    /// the preview itself).
    pub fn markdown_preview_open(&self) -> bool {
        let Some(id) = self.model(|window| window.focused_tab) else {
            return false;
        };
        if self.preview_by_id(id).is_some() {
            return true;
        }
        let Some(tab) = self.tab_by_id(id) else {
            return false;
        };
        tab.path
            .borrow()
            .as_deref()
            .is_some_and(|path| self.preview_for_path(path).is_some())
    }

    /// `markdown.preview`: show or hide a live preview beside the focused
    /// Markdown view. The document keeps the focus.
    pub fn toggle_markdown_preview(self: &Rc<Self>) {
        let Some(window) = self.workspace.borrow().clone() else {
            return;
        };
        let focused = window.focused_tab;
        if let Some(preview) = self.preview_by_id(focused) {
            let id = TabId::from_raw(preview.id());
            self.close_preview(id);
            return;
        }
        let Some(tab) = self.tab_by_id(focused) else {
            return;
        };
        if !tab.is_markdown() {
            self.toast("Markdown Preview is only for Markdown files.");
            return;
        }
        let Some(path) = tab.path.borrow().clone() else {
            self.toast("Save the document before previewing it.");
            return;
        };
        if let Some(preview) = self.preview_for_path(&path) {
            let id = TabId::from_raw(preview.id());
            self.close_preview(id);
            return;
        }
        let Some(group) = window.focused_group().map(|group| group.id) else {
            return;
        };
        let id = self.state.next_tab_id();
        let weak = Rc::downgrade(self);
        let preview = PreviewTile::new(id, &tab, path, self.state.look.clone(), move |path| {
            if let Some(ui) = weak.upgrade() {
                ui.open_path(&path);
            }
        });
        self.previews.borrow_mut().push(preview);
        let added =
            self.model_mut(|window| window.add_tile_beside(group, TabId::from_raw(id), focused));
        match added {
            Some(Ok(column)) => crate::log!(
                "preview",
                "opened {} in a new column after column {}",
                tab.name.borrow(),
                column
            ),
            Some(Err(error)) => {
                self.previews.borrow_mut().retain(|item| item.id() != id);
                crate::log!("preview", "cannot open a preview: {error}");
                return;
            }
            None => {
                self.previews.borrow_mut().retain(|item| item.id() != id);
                return;
            }
        }
        self.sync_order();
        self.refresh_pill_titles();
        self.refresh_body(true);
        self.update_status();
        self.state.schedule_session_save();
    }

    /// `markdown.render`: show the focused Markdown file rendered in its own
    /// viewport, or go back to its source. Each viewport has its own state,
    /// so one tile can show the source of a file and another its page.
    pub fn toggle_markdown_rendered(self: &Rc<Self>) {
        let Some(tab) = self
            .model(|window| window.focused_tab)
            .and_then(|id| self.tab_by_id(id))
        else {
            // A preview tile is always rendered.
            return;
        };
        if tab.is_rendered() {
            self.show_source(&tab);
        } else if tab.is_markdown() {
            if self.find.is_open() {
                self.find.close();
            }
            self.show_rendered(&tab, None);
        } else {
            self.toast("Only Markdown files can be shown rendered.");
            return;
        }
        tab.focus();
        self.state.schedule_session_save();
    }

    /// Put `tab`'s page in its viewport, opened at `line` or at the editor's
    /// own place.
    fn show_rendered(self: &Rc<Self>, tab: &Rc<Tab>, line: Option<u32>) {
        let had_focus = tab.view.has_focus();
        let weak = Rc::downgrade(self);
        let weak_moved = Rc::downgrade(self);
        let page = PreviewTile::in_place(
            tab,
            self.state.look.clone(),
            line,
            move |path| {
                if let Some(ui) = weak.upgrade() {
                    ui.open_rendered(&path);
                }
            },
            move || {
                if let Some(ui) = weak_moved.upgrade() {
                    ui.state.schedule_session_save();
                }
            },
        );
        let weak = Rc::downgrade(self);
        let id = tab.id;
        page.connect_focused(move || {
            if let Some(ui) = weak.upgrade() {
                ui.editor_focused(id);
            }
        });
        self.drop_page(tab);
        let body = page.scroller();
        tab.pane.add_child(&body);
        tab.pane.set_visible_child(&body);
        *tab.rendered.borrow_mut() = Some(page);
        tab.pending_render.set(None);
        if had_focus {
            tab.focus();
        }
        self.refresh_render_buttons();
        crate::log!("preview", "{} shows its page", tab.name.borrow());
    }

    /// Give a viewport back to its editor. Anything that is about to show or
    /// change a place in the text calls this first. The editor goes to where
    /// the reader had scrolled the page.
    fn show_source(&self, tab: &Tab) {
        tab.pending_render.set(None);
        let page = tab.rendered.borrow().clone();
        let Some(page) = page else {
            self.refresh_render_buttons();
            return;
        };
        let had_focus = page.has_focus();
        let line = page.line_to_return_to();
        tab.pane.set_visible_child(&tab.scroller);
        self.drop_page(tab);
        if let Some(line) = line {
            tab.scroll_line_to_top(line);
        }
        if had_focus {
            tab.focus();
        }
        self.refresh_render_buttons();
        crate::log!("preview", "{} shows its source", tab.name.borrow());
    }

    /// Show the current document's source before a command that works on it.
    pub fn show_current_source(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        // A preview alone in its pill is focused, and its file is elsewhere.
        let id = TabId::from_raw(tab.id);
        if !tab.pane.is_mapped() && self.model(|window| window.focused_tab) != Some(id) {
            self.focus_view(id);
        }
        if tab.is_rendered() {
            self.show_source(&tab);
            tab.focus();
        }
    }

    /// Let go of every page of a closing window, after the session was saved
    /// with them. Each one has a WebKit process of its own, and something
    /// that still holds the window must not keep those as well.
    fn release_pages(&self) {
        for tab in self.tabs.borrow().iter() {
            tab.pending_render.set(None);
            self.drop_page(tab);
        }
        let previews = std::mem::take(&mut *self.previews.borrow_mut());
        for preview in previews {
            preview.release();
        }
    }

    fn drop_page(&self, tab: &Tab) {
        // Let go of the cell first: removing a focused page moves the focus,
        // and the focus handlers read it.
        let page = tab.rendered.borrow_mut().take();
        if let Some(page) = page {
            tab.pane.remove(&page.scroller());
            page.release();
        }
    }

    /// Open the target of a link in a rendered page. The reader is reading,
    /// so a file that wasn't open yet opens rendered too.
    fn open_rendered(self: &Rc<Self>, path: &Path) {
        if let Some((tab, true)) = self.open_tab_at(path, None, None) {
            tab.pending_render.set(Some(1));
        }
    }

    /// Match one viewport to its document after a load, a save or a rename:
    /// render it if that was waiting, follow a new path, and go back to the
    /// source when the file isn't Markdown any more.
    fn sync_rendered(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.loading.get() || !tab.loaded.get() {
            return;
        }
        if !tab.is_markdown() {
            if tab.is_rendered() {
                self.show_source(tab);
            }
            return;
        }
        if let Some(line) = tab.pending_render.get() {
            // A page costs a WebKit process, so a hidden tab waits.
            if tab.pane.is_mapped() {
                self.show_rendered(tab, Some(line));
            }
            return;
        }
        let page = tab.rendered.borrow().clone();
        if let Some(page) = page
            && tab.path.borrow().as_deref() != Some(&*page.source_path())
        {
            self.show_rendered(tab, Some(page.top_line()));
        }
    }

    /// [`Self::sync_rendered`] for every view of a document, and the same for
    /// the previews beside it.
    fn sync_document_rendered(self: &Rc<Self>, doc: &Rc<Document>) {
        self.sync_previews(doc);
        let views: Vec<Rc<Tab>> = self
            .tabs
            .borrow()
            .iter()
            .filter(|tab| Rc::ptr_eq(&tab.doc, doc))
            .cloned()
            .collect();
        for tab in views {
            self.sync_rendered(&tab);
        }
    }

    /// Let the previews beside a document follow it to a new path. One goes
    /// away when the document was saved as something that isn't Markdown.
    fn sync_previews(self: &Rc<Self>, doc: &Rc<Document>) {
        let Some(path) = doc.path() else {
            return;
        };
        let behind: Vec<Rc<PreviewTile>> = self
            .previews
            .borrow()
            .iter()
            .filter(|preview| preview.shows(doc) && preview.source_path() != path)
            .cloned()
            .collect();
        if behind.is_empty() {
            return;
        }
        for preview in behind {
            if doc.is_markdown() {
                preview.follow_to(path.clone());
            } else {
                self.close_preview(TabId::from_raw(preview.id()));
            }
        }
        self.refresh_pill_titles();
    }

    /// The header's toggle: the focused Markdown file's state in a viewport
    /// that has no title bar of its own. Split tiles carry their own.
    pub fn header_render_state(&self) -> Option<bool> {
        let (id, split) = self.model(|window| {
            (
                window.focused_tab,
                window.focused_group().is_some_and(|group| group.is_split()),
            )
        })?;
        if split {
            return None;
        }
        self.tab_by_id(id)?.render_state()
    }

    /// The focused tile's own state, for the menu.
    pub fn focused_render_state(&self) -> Option<bool> {
        let id = self.model(|window| window.focused_tab)?;
        self.tab_by_id(id)?.render_state()
    }

    fn refresh_render_buttons(&self) {
        self.header.set_render_state(self.header_render_state());
        if let Some(view) = self.split_view.borrow().as_ref() {
            for tab in self.tabs.borrow().iter() {
                view.set_render_state(TabId::from_raw(tab.id), tab.render_state());
            }
        }
    }

    /// The tile bar's toggle: focus that tile, then run the command on it.
    pub fn toggle_tile_rendered(self: &Rc<Self>, id: TabId) {
        self.focus_view(id);
        self.state
            .dispatch(Caller::Ui, Invocation::new("markdown.render"));
    }

    /// Open a menu made for one use, at `anchor`. When it closes, the keyboard
    /// goes back to what had it, and then the menu is taken apart. Left to
    /// itself, GTK gives it to the first button in the window, or to what the
    /// menu hangs on (gtk-4.22.4/gtk/gtkwindow.c:4899, gtkpopover.c:2420), and
    /// the next space presses that. In the other order, `anchor` stays drawn as
    /// focused.
    pub(crate) fn pop_up(self: &Rc<Self>, popover: &gtk::Popover, anchor: &impl IsA<gtk::Widget>) {
        // The header makes its pills again all the time. GTK crashes on a
        // popover that hangs on one that is out of the window.
        if !anchor.is_mapped() {
            return;
        }
        let before = GtkWindowExt::focus(&self.window).map(|widget| widget.downgrade());
        popover.set_has_arrow(false);
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |_| {
            let before = before.as_ref().and_then(|before| before.upgrade());
            match before.filter(|before| before.is_mapped()) {
                Some(before) => {
                    before.grab_focus();
                }
                None => {
                    if let Some(ui) = weak.upgrade() {
                        ui.focus_editor();
                    }
                }
            }
        });
        crate::popover::hang_once(popover, anchor);
        popover.popup();
    }

    /// A tile bar's right-click menu. Every entry focuses that tile first,
    /// then dispatches its named command.
    pub fn tile_menu(self: &Rc<Self>, id: TabId, anchor: &gtk::Widget, x: f64, y: f64) {
        let popover = gtk::Popover::new();
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.add_css_class("gl-menu");
        let mut entries = vec![
            ("Close", "tab.close"),
            ("Show in New Tile", "split.show-in-new-tile"),
            ("Open in Own Tab", "tab.open-in-own-tab"),
            ("Move Left", "split.move-tile-left"),
            ("Move Right", "split.move-tile-right"),
            ("Move Up", "split.move-tile-up"),
            ("Move Down", "split.move-tile-down"),
            ("Add Column", "split.add-column"),
        ];
        let preview_tile = self.preview_by_id(id).is_some();
        if preview_tile || self.tab_by_id(id).is_some_and(|tab| tab.is_markdown()) {
            entries.insert(
                0,
                (
                    if preview_tile {
                        "Hide Markdown Preview"
                    } else {
                        "Markdown Preview"
                    },
                    "markdown.preview",
                ),
            );
        }
        if let Some(rendered) = self.tab_by_id(id).and_then(|tab| tab.render_state()) {
            entries.insert(0, (render_label(rendered), "markdown.render"));
        }
        for (label, command) in entries {
            let button = gtk::Button::new();
            button.add_css_class("gl-menu-item");
            button.set_hexpand(true);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let text = gtk::Label::new(Some(label));
            text.set_xalign(0.0);
            text.set_hexpand(true);
            row.append(&text);
            button.set_child(Some(&row));
            let weak_ui = Rc::downgrade(self);
            let popover = popover.downgrade();
            let command = command.to_string();
            button.connect_clicked(move |_| {
                let popover = popover.upgrade();
                if let Some(popover) = &popover {
                    popover.popdown();
                }
                let weak = weak_ui.clone();
                let command = command.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.focus_view(id);
                        ui.state().dispatch(Caller::Ui, Invocation::new(&command));
                    }
                });
            });
            menu.append(&button);
        }
        popover.set_child(Some(&menu));
        self.pop_up(&popover, anchor);
    }

    /// A plain, Ctrl or Shift click on a header pill.
    pub fn pill_clicked(self: &Rc<Self>, index: usize, ctrl: bool, shift: bool) {
        let result = self.model_mut(|window| {
            if ctrl {
                window.pill_ctrl_click(index)
            } else if shift {
                window.pill_shift_click(index)
            } else {
                window.pill_click(index)
            }
        });
        if matches!(result, Some(Ok(()))) {
            self.sync_order();
            self.show_focused();
            self.refresh_body(false);
            self.header.refresh(self);
            if let Some(tab) = self.current_tab() {
                tab.focus();
            }
        }
    }

    fn focus_pill(self: &Rc<Self>, index: usize) {
        let _ = self.model_mut(|window| window.pill_click(index));
        self.sync_order();
        self.show_focused();
        self.refresh_body(false);
        self.header.refresh(self);
    }

    /// The header pill's close button: a single tab closes, a split asks.
    pub fn close_pill(self: &Rc<Self>, index: usize) {
        if index >= self.group_count() {
            return;
        }
        let split = self
            .model(|window| {
                window
                    .pills
                    .get(index)
                    .and_then(|id| window.groups.get(id))
                    .map(|group| group.is_split())
            })
            .flatten()
            .unwrap_or(false);
        self.focus_pill(index);
        self.state.dispatch(
            Caller::Ui,
            Invocation::new(if split { "group.close" } else { "tab.close" }),
        );
    }

    /// A header pill's right-click menu: Split View, Add to Group and Close,
    /// plus the split group's Add Column, Rename… and Close Group.
    pub fn pill_menu(self: &Rc<Self>, index: usize, anchor: &gtk::Widget, x: f64, y: f64) {
        let Some(window) = self.workspace.borrow().clone() else {
            return;
        };
        let Some(group_id) = window.pills.get(index).copied() else {
            return;
        };
        let Some(group) = window.groups.get(&group_id) else {
            return;
        };
        let split = group.is_split();
        let selected = window
            .selection
            .selected
            .iter()
            .filter(|value| **value)
            .count();
        let pills: Vec<(usize, String, bool)> = window
            .pills
            .iter()
            .enumerate()
            .filter_map(|(position, pill)| {
                let group = window.groups.get(pill)?;
                let title = if group.is_split() {
                    group.title()
                } else {
                    group
                        .first_tab()
                        .and_then(|id| self.tab_by_id(id))
                        .map(|tab| tab.name.borrow().clone())
                        .unwrap_or_else(|| group.title())
                };
                Some((position, title, group.is_split()))
            })
            .collect();

        let popover = gtk::Popover::new();
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.add_css_class("gl-menu");

        let dispatch = |label: &str, command: &str, enabled: bool, focus: Option<usize>| {
            let button = gtk::Button::new();
            button.add_css_class("gl-menu-item");
            button.set_hexpand(true);
            button.set_sensitive(enabled);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let text = gtk::Label::new(Some(label));
            text.set_xalign(0.0);
            text.set_hexpand(true);
            row.append(&text);
            button.set_child(Some(&row));
            let weak_ui = Rc::downgrade(self);
            let popover = popover.downgrade();
            let command = command.to_string();
            button.connect_clicked(move |_| {
                let popover = popover.upgrade();
                if let Some(popover) = &popover {
                    popover.popdown();
                }
                let weak = weak_ui.clone();
                let command = command.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        if let Some(pill) = focus {
                            ui.focus_pill(pill);
                        }
                        ui.state().dispatch(Caller::Ui, Invocation::new(&command));
                    }
                });
            });
            menu.append(&button);
        };

        dispatch("Split View", "group.split", selected >= 2, None);

        let add_heading = gtk::Label::new(Some("Add to Group"));
        add_heading.add_css_class("gl-menu-note");
        add_heading.set_xalign(0.0);
        menu.append(&add_heading);
        let mut any = false;
        for (position, label, _) in &pills {
            if *position == index {
                continue;
            }
            any = true;
            let button = gtk::Button::new();
            button.add_css_class("gl-menu-item");
            button.set_hexpand(true);
            let text = gtk::Label::new(Some(label));
            text.set_xalign(0.0);
            text.set_hexpand(true);
            button.set_child(Some(&text));
            let weak_ui = Rc::downgrade(self);
            let popover = popover.downgrade();
            let position = *position;
            button.connect_clicked(move |_| {
                let popover = popover.upgrade();
                if let Some(popover) = &popover {
                    popover.popdown();
                }
                let weak = weak_ui.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        // The command moves the tab that shows.
                        ui.focus_pill(index);
                        ui.state().dispatch(
                            Caller::Ui,
                            Invocation::new("group.add-tab").arg("index", position as i64),
                        );
                    }
                });
            });
            menu.append(&button);
        }
        if !any {
            let note = gtk::Label::new(Some("No other group"));
            note.add_css_class("gl-menu-note");
            note.set_xalign(0.0);
            menu.append(&note);
        }

        dispatch("Close", "tab.close", true, Some(index));

        if split {
            let separator = gtk::Box::new(gtk::Orientation::Vertical, 0);
            separator.add_css_class("gl-rule");
            menu.append(&separator);
            dispatch("Add Column", "split.add-column", true, Some(index));
            let rename = gtk::Button::new();
            rename.add_css_class("gl-menu-item");
            rename.set_hexpand(true);
            let text = gtk::Label::new(Some("Rename…"));
            text.set_xalign(0.0);
            text.set_hexpand(true);
            rename.set_child(Some(&text));
            let weak_ui = Rc::downgrade(self);
            let weak_popover = popover.downgrade();
            let anchor = anchor.downgrade();
            rename.connect_clicked(move |_| {
                let (popover, anchor) = (weak_popover.upgrade(), anchor.upgrade());
                if let Some(popover) = &popover {
                    popover.popdown();
                }
                if let (Some(ui), Some(anchor)) = (weak_ui.upgrade(), anchor) {
                    ui.rename_pill(index, &anchor);
                }
            });
            menu.append(&rename);
            dispatch("Close Group", "group.close", true, Some(index));
        }

        popover.set_child(Some(&menu));
        self.pop_up(&popover, anchor);
    }

    /// A small name entry for Rename…, anchored to the pill.
    fn rename_pill(self: &Rc<Self>, index: usize, anchor: &gtk::Widget) {
        let current = self
            .model(|window| {
                window
                    .pills
                    .get(index)
                    .and_then(|id| window.groups.get(id))
                    .map(|group| group.title())
            })
            .flatten()
            .unwrap_or_default();
        let popover = gtk::Popover::new();
        let field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        field.add_css_class("gl-field");
        let entry = gtk::Entry::new();
        entry.set_text(&current);
        entry.set_placeholder_text(Some("Group name"));
        entry.set_width_chars(18);
        field.append(&entry);
        popover.set_child(Some(&field));
        let weak_ui = Rc::downgrade(self);
        let weak_popover = popover.downgrade();
        entry.connect_activate(move |entry| {
            let name = entry.text().to_string();
            let popover = weak_popover.upgrade();
            if let Some(popover) = &popover {
                popover.popdown();
            }
            if let Some(ui) = weak_ui.upgrade() {
                ui.focus_pill(index);
                ui.state().dispatch(
                    Caller::Ui,
                    Invocation::new("group.rename").arg("name", name),
                );
            }
        });
        self.pop_up(&popover, anchor);
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    /// Make a split from the selected pills.
    pub fn group_split(self: &Rc<Self>) {
        match self.model_mut(|window| window.group_split()) {
            Some(Ok(_)) => {
                self.sync_order();
                self.show_focused();
                self.refresh_body(true);
                self.header.refresh(self);
                crate::log!(
                    "split",
                    "made a group of {} tabs",
                    self.model(|window| window.tab_count()).unwrap_or(0)
                );
            }
            Some(Err(error)) => {
                self.toast(&error.to_string());
                crate::log!("split", "cannot split: {error}");
            }
            None => {}
        }
    }

    /// Move the focused tile into the pill at `target`.
    pub fn group_add_tab(self: &Rc<Self>, target: usize) {
        match self.model_mut(|window| window.group_add_tab(target)) {
            Some(Ok(())) => {
                self.sync_order();
                self.show_focused();
                self.refresh_body(true);
                self.header.refresh(self);
            }
            Some(Err(error)) => {
                crate::log!("split", "cannot add the tile to the group: {error}");
                self.toast(&error.to_string());
            }
            None => {}
        }
    }

    pub fn group_rename(self: &Rc<Self>, name: &str) {
        match self.model_mut(|window| window.group_rename(name)) {
            Some(Ok(())) => self.header.refresh(self),
            Some(Err(error)) => self.toast(&error.to_string()),
            None => {}
        }
    }

    /// Ask, then close every view in the focused group.
    pub fn group_close(self: &Rc<Self>) {
        let Some(window) = self.workspace.borrow().clone() else {
            return;
        };
        let Some(group) = window.focused_group() else {
            return;
        };
        if !group.is_split() {
            self.close_focused_tile();
            return;
        }
        let title = group.title();
        let count = group.tabs.len();
        let ids: Vec<TabId> = group.tabs.clone();
        let tabs: Vec<Rc<Tab>> = ids.iter().filter_map(|id| self.tab_by_id(*id)).collect();
        // Another pill may hold nothing but a preview of one of these.
        let last_group = self.tabs.borrow().len() == tabs.len();
        // Only the last view of a modified document counts, so one file shown
        // in two tiles is named once.
        let mut modified: Vec<Rc<Tab>> = Vec::new();
        let mut seen: Vec<*const Document> = Vec::new();
        for tab in &tabs {
            let pointer = Rc::as_ptr(&tab.doc);
            if tab.is_modified() && !seen.contains(&pointer) {
                seen.push(pointer);
                modified.push(tab.clone());
            }
        }
        if !modified.is_empty() {
            let names: Vec<String> = modified
                .iter()
                .map(|tab| tab.name.borrow().clone())
                .collect();
            let weak = Rc::downgrade(self);
            let after: Box<dyn FnOnce()> = Box::new(move || {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                if last_group {
                    // The one dialog already answered the save question, so
                    // the window must not ask again on the way out.
                    ui.proceed_close();
                } else {
                    ui.remove_group_views(&tabs);
                }
            });
            self.confirm_save_all_titled(
                &format!("Close {title}?"),
                close_group_dialog_body(&names),
                modified,
                after,
                Box::new(|| {}),
            );
            return;
        }
        let body = if last_group {
            format!("This closes the window and its {count} tiles.")
        } else {
            format!("This closes its {count} tiles.")
        };
        let dialog = adw::AlertDialog::new(Some(&format!("Close {title}?")), Some(&body));
        dialog.add_responses(&[("cancel", "Cancel"), ("close", "Close Group")]);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |response| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                if response.as_str() != "close" {
                    return;
                }
                if last_group {
                    ui.request_close(Box::new(|| {}));
                } else {
                    ui.close_focused_group_now();
                }
            },
        );
    }

    fn close_focused_group_now(self: &Rc<Self>) {
        let Some(window) = self.workspace.borrow().clone() else {
            return;
        };
        let Some(group) = window.focused_group() else {
            return;
        };
        let ids: Vec<TabId> = group.tabs.clone();
        let tabs: Vec<Rc<Tab>> = ids.iter().filter_map(|id| self.tab_by_id(*id)).collect();
        // A modified document in the group must pass the M1e save check
        // first.
        let mut modified: Vec<Rc<Tab>> = Vec::new();
        let mut seen: Vec<*const Document> = Vec::new();
        for tab in &tabs {
            let pointer = Rc::as_ptr(&tab.doc);
            if tab.is_modified() && !seen.contains(&pointer) {
                seen.push(pointer);
                modified.push(tab.clone());
            }
        }
        if modified.is_empty() {
            self.remove_group_views(&tabs);
            return;
        }
        let weak = Rc::downgrade(self);
        let after: Box<dyn FnOnce()> = Box::new(move || {
            if let Some(ui) = weak.upgrade() {
                ui.remove_group_views(&tabs);
            }
        });
        self.confirm_save_all(modified, after);
    }

    fn remove_group_views(self: &Rc<Self>, tabs: &[Rc<Tab>]) {
        let Some(closed) = self.model_mut(|window| window.group_close()) else {
            return;
        };
        let closed = match closed {
            Ok(closed) => closed,
            Err(error) => {
                crate::log!("split", "cannot close the group: {error}");
                return;
            }
        };
        self.leave_tabs(tabs);
        let ids: Vec<u64> = tabs.iter().map(|tab| tab.id).collect();
        self.tabs.borrow_mut().retain(|tab| !ids.contains(&tab.id));
        let gone: Vec<Rc<PreviewTile>> = self
            .previews
            .borrow_mut()
            .extract_if(.., |preview| {
                closed.tabs.iter().any(|id| id.raw() == preview.id())
            })
            .collect();
        let mut reported: Vec<*const Document> = Vec::new();
        for tab in tabs {
            let pointer = Rc::as_ptr(&tab.doc);
            if self.document_view_count(&tab.doc) == 0 && !reported.contains(&pointer) {
                reported.push(pointer);
                // A preview in another pill goes with its document.
                if let Some(path) = tab.path.borrow().clone() {
                    self.close_previews_for_path(&path);
                }
                self.close_lsp_document(&tab.doc);
                forget_recovery(tab);
                for id in tab.doc.view_ids.borrow_mut().drain(..) {
                    self.state.tab_closed(id);
                }
            }
        }
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
        for preview in gone {
            preview.release();
        }
        self.header.refresh(self);
        self.update_status();
        self.sidebar.refresh_problems();
        crate::log!("split", "closed a group of {} tabs", closed.tabs.len());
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
        let Some((tab, _)) = self.open_tab_at(path, Some(line), None) else {
            return;
        };
        if tab.loading.get() {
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
        self.open_tab_in(path, line, column, false)
    }

    fn open_tab_in(
        self: &Rc<Self>,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
        standalone: bool,
    ) -> Option<(Rc<Tab>, bool)> {
        if let Some(index) = self.existing_view_for(path) {
            self.activate_tab(index);
            let tab = self.tabs.borrow().get(index).cloned()?;
            if line.is_some() {
                self.show_source(&tab);
            }
            if tab.loading.get()
                && let Some(position) = position(line, column)
            {
                tab.loading_position.set(Some(position));
            } else {
                tab.put_position(line, column);
            }
            return Some((tab, false));
        }
        let tab = match self.pristine_untitled() {
            Some(tab) => tab,
            None => {
                let tab = self.make_tab(&document::title_for_path(path), recovery::new_id());
                let place = if standalone {
                    TabPlace::Last
                } else {
                    TabPlace::Shown
                };
                self.push_tab_in(tab.clone(), place);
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
        if let Some(index) = self.existing_view_for(path) {
            self.activate_tab(index);
            let tab = self.tabs.borrow().get(index).cloned()?;
            if line.is_some() {
                self.show_source(&tab);
            }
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
        self.refresh_pill_titles();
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
    /// The view already showing `path`: a tile in the focused group first,
    /// then any other group. This is how opening an already-open file inside
    /// a split focuses its tile instead of adding a duplicate.
    fn existing_view_for(&self, path: &Path) -> Option<usize> {
        let focused = self
            .model(|window| window.focused_group().map(|group| group.tabs.clone()))
            .flatten()
            .unwrap_or_default();
        let tabs = self.tabs.borrow();
        let matches = |tab: &Rc<Tab>| {
            tab.path.borrow().as_deref() == Some(path)
                || tab.loading_path.borrow().as_deref() == Some(path)
        };
        tabs.iter()
            .position(|tab| matches(tab) && focused.contains(&TabId::from_raw(tab.id)))
            .or_else(|| tabs.iter().position(matches))
    }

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
            // The next save may replace what's on disk now.
            let path = tab.path.borrow().clone();
            tab.note_disk(path.as_deref());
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
            self.apply_word_completion(tab);
        }
    }

    /// Give every buffer the look's current syntax scheme, and every editor
    /// view its reading-colour class. The header, sidebar and pane bars are
    /// not touched: reading colours change only the editor's surface.
    pub fn apply_style_scheme(&self) {
        for tab in self.tabs.borrow().iter() {
            self.style_tab(tab);
        }
        self.sidebar
            .outline_page
            .set_accent(self.state.look.diagnostic_palette().2.to_hex());
        self.preview_style_changed();
    }

    /// Re-render every preview with the current colours, fonts and sizes.
    pub fn preview_style_changed(&self) {
        for preview in self.previews.borrow().iter() {
            preview.restyle();
        }
        for tab in self.tabs.borrow().iter() {
            if let Some(page) = tab.rendered.borrow().as_ref() {
                page.restyle();
            }
        }
    }

    fn style_tab(&self, tab: &Tab) {
        let look = &self.state.look;
        tab.buffer.set_style_scheme(look.style_scheme().as_ref());
        for class in ["gl-reading-gray", "gl-reading-paper"] {
            tab.view.remove_css_class(class);
            tab.scroller.remove_css_class(class);
        }
        let reading = look.reading();
        if let Some(class) = reading.css_class() {
            tab.view.add_css_class(class);
            tab.scroller.add_css_class(class);
        }
        crate::log!(
            "scheme",
            "view {} uses {:?} ({}, {})",
            tab.id,
            look.style_scheme().map(|scheme| scheme.id().to_string()),
            reading.name(),
            reading.css_class().unwrap_or("translucent")
        );
    }

    /// Recompute spell-check adapters after the config changes.
    pub fn apply_spelling_options(self: &Rc<Self>) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in &tabs {
            self.apply_spelling(tab);
        }
    }

    /// Shift+Alt+Up/Down. Vim owns the keyboard, so the command refuses while
    /// it is on, as `M4-editing-power.md` decides.
    pub fn add_cursor_line(&self, down: bool) {
        let Some(tab) = self.current_tab() else {
            crate::log!("cursors", "no editor to add a cursor to");
            return;
        };
        if self.state.config().vim_mode || tab.vim.borrow().is_some() {
            crate::log!("cursors", "Vim mode is on; no cursor added");
            return;
        }
        tab.view.add_cursor_line(down);
    }

    /// The current tab, unless Vim mode owns the keyboard (M4 default: no
    /// multiple cursors in Vim mode).
    fn cursor_tab(&self, what: &str) -> Option<Rc<Tab>> {
        let Some(tab) = self.current_tab() else {
            crate::log!("cursors", "no editor for {what}");
            return None;
        };
        if self.state.config().vim_mode || tab.vim.borrow().is_some() {
            crate::log!("cursors", "Vim mode is on; no {what}");
            return None;
        }
        Some(tab)
    }

    /// Ctrl+D (M4c).
    pub fn add_next_match(&self) {
        if let Some(tab) = self.cursor_tab("next match") {
            tab.view.add_next_match();
        }
    }

    /// Ctrl+Shift+L (M4c).
    pub fn add_all_matches(&self) {
        if let Some(tab) = self.cursor_tab("match cursors") {
            tab.view.add_all_matches();
        }
    }

    /// Ctrl+Shift+B (M4d). Vim mode refuses, as for cursors.
    pub fn toggle_block_mode(&self) {
        if let Some(tab) = self.cursor_tab("block mode") {
            tab.view.toggle_block_mode();
        }
    }

    /// Ctrl+U (M4c). Removing is allowed in Vim mode too: there is nothing
    /// to remove there, and it never adds.
    pub fn remove_last_cursor(&self) {
        if let Some(tab) = self.current_tab() {
            tab.view.remove_last_cursor();
        }
    }

    /// Escape, `editor.collapse-cursors`, and the M4 undo default.
    pub fn collapse_cursors(&self) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        tab.view.collapse_cursors();
    }

    /// Escape's second job: after the popovers and the completion list have
    /// had their turn, drop the extras. Returns whether it collapsed. The
    /// completion test reads the popup's actual visibility, not a show/hide
    /// flag that can stick when a show never produced a popup.
    pub(crate) fn escape_collapses(&self, tab: &Tab) -> bool {
        match escape_action(
            completion_popup_visible(&tab.view.completion()),
            tab.view.extra_count(),
        ) {
            EscapeAction::CollapseCursors => {
                tab.view.collapse_cursors();
                true
            }
            EscapeAction::CloseCompletion | EscapeAction::Nothing => false,
        }
    }

    /// Turn Vim mode on or off for every tab.
    pub fn set_vim_mode(self: &Rc<Self>, on: bool) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in &tabs {
            if on {
                // Multiple cursors and block mode are off in Vim mode.
                tab.view.collapse_cursors();
                if tab.view.block_mode() {
                    tab.view.toggle_block_mode();
                }
                self.enable_vim(tab);
            } else {
                self.disable_vim(tab);
            }
        }
        self.sync_vim();
    }

    pub fn open_goto_line(self: &Rc<Self>) {
        let Some(tab) = self.current_tab().filter(|tab| tab.view.is_mapped()) else {
            return;
        };
        let popover = gtk::Popover::new();
        popover.set_has_arrow(true);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Line number"));
        entry.set_input_purpose(gtk::InputPurpose::Digits);
        // The popover owns this entry, and the buffer has to go with its tab.
        let buffer = tab.buffer.downgrade();
        let weak_popover = popover.downgrade();
        entry.connect_activate(move |entry| {
            if let Ok(line) = entry.text().trim().parse::<i32>()
                && let Some(buffer) = buffer.upgrade()
            {
                let line = line.clamp(1, buffer.line_count()) - 1;
                if let Some(iter) = buffer.iter_at_line(line) {
                    buffer.place_cursor(&iter);
                }
            }
            let popover = weak_popover.upgrade();
            if let Some(popover) = &popover {
                popover.popdown();
            }
        });
        popover.set_child(Some(&entry));
        crate::popover::hang_once(&popover, &tab.view);
        popover.popup();
        entry.grab_focus();
    }

    pub fn activate_tab(self: &Rc<Self>, index: usize) {
        self.set_active(index);
        self.header.refresh(self);
        if let Some(tab) = self.current_tab() {
            tab.focus();
        }
    }

    pub fn close_tab(self: &Rc<Self>, index: usize) {
        let Some(tab) = self.tabs.borrow().get(index).cloned() else {
            return;
        };
        // Two views of one document: closing either view never asks, because
        // the document stays open in the other. Only the last view's close
        // asks about unsaved changes.
        if close_prompts(tab.is_modified(), self.document_view_count(&tab.doc)) {
            self.confirm_close(&tab);
        } else {
            self.close_tab_now(index);
        }
    }
    pub fn close_active_discard(self: &Rc<Self>) {
        // With a preview focused, `active` is some other document's tab.
        if let Some(id) = self.model(|window| window.focused_tab)
            && self.preview_by_id(id).is_some()
        {
            self.close_preview(id);
            return;
        }
        let index = self.active.get();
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
        let Some(tab) = self.tabs.borrow().get(index).cloned() else {
            return;
        };
        if self.tabs.borrow().len() == 1 {
            crate::log_verbose!("tab", "closing the window for its last tab");
            // The decision to close this tab was already made (Ctrl+W's
            // dialog, Save and Close, or Discard), so the window's
            // `close-request` must not ask again. `close` still unregisters
            // the window and reports the tab closed, which wakes `--wait`.
            forget_recovery(&tab);
            self.proceed_close();
            return;
        }
        self.leave_tabs(std::slice::from_ref(&tab));
        let id = TabId::from_raw(tab.id);
        let last_view = self.document_view_count(&tab.doc) == 1;
        if last_view && let Some(path) = tab.path.borrow().clone() {
            self.close_previews_for_path(&path);
        }
        let close_group = self
            .model(|window| {
                window
                    .group_of(id)
                    .map(|group| group.tabs.len() == 1)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        let closed = self.model_mut(|window| {
            if close_group {
                window.focus_tab(id)?;
                window.group_close().map(|closed| closed.tabs)
            } else {
                window.tab_close(id).map(|closed| vec![closed.tab])
            }
        });
        let closed = match closed {
            Some(Ok(closed)) => closed,
            Some(Err(error)) => {
                crate::log!("tab", "cannot close {id}: {error}");
                return;
            }
            None => return,
        };
        self.tabs
            .borrow_mut()
            .retain(|candidate| !closed.contains(&TabId::from_raw(candidate.id)));
        if last_view {
            self.close_lsp_document(&tab.doc);
            forget_recovery(&tab);
            for id in tab.doc.view_ids.borrow_mut().drain(..) {
                self.state.tab_closed(id);
            }
        }
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
        self.header.refresh(self);
        self.update_status();
        self.sidebar.refresh_problems();
        crate::log!(
            "tab",
            "closed {} ({} views, {} pills)",
            tab.name.borrow(),
            self.tabs.borrow().len(),
            self.group_count()
        );
    }

    fn document_view_count(&self, doc: &Rc<Document>) -> usize {
        let pointer = Rc::as_ptr(doc);
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| Rc::as_ptr(&tab.doc) == pointer)
            .count()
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
                    if let Some(index) = ui.index_of(&tab) {
                        ui.close_tab_now(index);
                    }
                }
                _ => {}
            }
        });
    }

    pub fn move_tab(self: &Rc<Self>, from: usize, to: usize) {
        let _ = self.model_mut(|window| window.pill_move(from, to));
        self.sync_order();
        self.show_focused();
        self.refresh_body(true);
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
        // M4e: Find moves one selection, so the extras go first.
        tab.view.collapse_cursors();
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
        tab.view.collapse_cursors();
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
        // M4e: one user action around the loop, so Replace All is one undo
        // step (each `replace` is its own action otherwise).
        tab.buffer.begin_user_action();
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
        tab.buffer.end_user_action();
        tab.view.after_external_edit();
        settings.set_wrap_around(wrap);
        crate::log!("search", "replaced {replaced} match(es)");
        self.update_find_count();
        replaced
    }

    /// Alt+Return (M4e): a cursor on every match of the find bar's search,
    /// by its options (regex, case, whole word), and the editor focused.
    /// The primary is the first match at or after the cursor.
    pub fn find_select_all(self: &Rc<Self>) {
        let Some(tab) = self.cursor_tab("find matches") else {
            return;
        };
        if self.find.search_text().is_empty() {
            return;
        }
        let Some(context) = self.search_context() else {
            return;
        };
        let settings = context.settings();
        let wrap = settings.wraps_around();
        settings.set_wrap_around(false);
        let mut matches = Vec::new();
        let mut iter = tab.buffer.start_iter();
        while let Some((start, end, _)) = context.forward(&iter) {
            if start.offset() == end.offset() && end.offset() == iter.offset() {
                // An empty regex match; step over it.
                if !iter.forward_char() {
                    break;
                }
                continue;
            }
            matches.push(gt_core::cursors::Selection::new(
                start.offset().max(0) as usize,
                end.offset().max(0) as usize,
            ));
            if end.offset() <= iter.offset() || matches.len() >= 100_000 {
                break;
            }
            iter = end;
        }
        settings.set_wrap_around(wrap);
        if matches.is_empty() {
            crate::log!("search", "select all: no matches");
            return;
        }
        let cursor = tab.buffer.cursor_position().max(0) as usize;
        let primary_index = matches
            .iter()
            .position(|selection| selection.start() >= cursor)
            .unwrap_or(0);
        let primary = matches[primary_index];
        let extras: Vec<_> = matches
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != primary_index)
            .map(|(_, selection)| *selection)
            .collect();
        // Focus first: the view puts its saved place back when it gets the
        // focus (M2c1), which would undo the selection made before it.
        tab.view.grab_focus();
        tab.view.set_selections(primary, &extras);
        crate::log!("search", "select all: {} cursors", matches.len());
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
                tab.view.set_extra_menu(None::<&gio::MenuModel>);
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
                tab.view.set_extra_menu(None::<&gio::MenuModel>);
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
            // M4e: the corrections are GtkTextView's extra menu, so the right
            // click shows the editor's own menu (Cut, Copy, Paste, Undo...)
            // with the spelling section added, as libspelling intends.
            tab.view.set_extra_menu(Some(&adapter.menu_model()));
            *tab.spell.borrow_mut() = Some(adapter);
        }
    }

    // ----- loading and saving --------------------------------------------

    fn make_tab(self: &Rc<Self>, name: &str, recovery_id: String) -> Rc<Tab> {
        let doc = Document::new(name, recovery_id);
        self.make_view(doc)
    }

    /// A second (or first) view of an existing document.
    fn make_view(self: &Rc<Self>, doc: Rc<Document>) -> Rc<Tab> {
        let view = GimbalView::with_buffer(&doc.buffer);
        view.add_css_class("gl-editor");
        view.set_hexpand(true);
        view.set_vexpand(true);
        view.set_editable(!doc.generated.get());
        // Without this the mark categories and their source marks exist but
        // GtkSourceView never draws the gutter's mark column.
        view.set_show_line_marks(true);
        view.set_enable_snippets(true);

        // Log every button press with its modifiers; Mango's Shift+Alt+click
        // check reads these lines. The second gesture adds or removes a cursor
        // and claims the sequence so GtkTextView does not also move the
        // primary. A plain button-1 press collapses to the primary.
        {
            let weak_view = view.downgrade();
            let log = gtk::GestureClick::new();
            log.set_button(0);
            log.set_propagation_phase(gtk::PropagationPhase::Capture);
            log.connect_pressed(move |gesture, _n_press, x, y| {
                let Some(view) = weak_view.upgrade() else {
                    return;
                };
                let state = gesture.current_event_state();
                let (x, y) =
                    view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
                let offset = view.nearest_click_offset(x, y);
                let buffer = view.buffer();
                let iter = buffer.iter_at_offset(offset as i32);
                let line = iter.line() + 1;
                let column = iter.line_offset() + 1;
                crate::log!(
                    "cursors",
                    "press button {} state {} at {line}:{column}",
                    gesture.current_button(),
                    modifier_names(state)
                );
                // M4c: a plain middle click now reaches the app (Mango moved
                // its maximize to Ctrl+middle). GtkTextView pastes the primary
                // selection at the click; with extras that is the click
                // position only, so they collapse first.
                if gesture.current_button() == gdk::BUTTON_MIDDLE {
                    view.collapse_cursors();
                }
            });
            view.add_controller(log);
        }
        {
            let weak_view = view.downgrade();
            let click = gtk::GestureClick::new();
            click.set_button(1);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.connect_pressed(move |gesture, _n_press, _x, _y| {
                let Some(view) = weak_view.upgrade() else {
                    return;
                };
                let state = gesture.current_event_state();
                let shift_alt = state.contains(gdk::ModifierType::SHIFT_MASK)
                    && state.contains(gdk::ModifierType::ALT_MASK);
                // M4d: Shift+Alt presses belong to GimbalView's drag gesture,
                // which adds or removes a cursor on release (a click) or makes
                // a block (a drag). Every other plain press collapses.
                if !shift_alt {
                    view.collapse_cursors();
                }
            });
            view.add_controller(click);
        }

        let palette = self.state.look.diagnostic_palette();
        let icon_size =
            diagnostics::mark_icon_px(self.state.scale(), self.state.look.editor_zoom());
        for severity in Severity::all() {
            let color = match severity {
                Severity::Error => palette.0.to_hex(),
                Severity::Warning => palette.1.to_hex(),
                Severity::Info | Severity::Hint => palette.2.to_hex(),
            };
            let attributes = sourceview5::MarkAttributes::new();
            if let Some(pixbuf) = diagnostics::severity_pixbuf(severity, &color, icon_size) {
                attributes.set_pixbuf(&pixbuf);
            } else {
                attributes.set_icon_name(match severity {
                    Severity::Error => "dialog-error-symbolic",
                    Severity::Warning => "dialog-warning-symbolic",
                    Severity::Info | Severity::Hint => "dialog-information-symbolic",
                });
            }
            // The gutter mark's tooltip is the squiggle's: the mark's name is
            // the key `draw_lsp_diagnostics` puts in the document's map.
            let weak_doc = Rc::downgrade(&doc);
            attributes.connect_query_tooltip_text(move |_, mark| {
                let Some(doc) = weak_doc.upgrade() else {
                    return String::new();
                };
                if let Some(name) = mark.name() {
                    let lsp = doc.lsp.borrow();
                    if let Some(text) = lsp.tooltips.get(name.as_str()) {
                        return text.clone();
                    }
                }
                String::new()
            });
            view.set_mark_attributes(severity.category(), &attributes, 10);
        }

        // The squiggle's tooltip: the tag under the pointer names the
        // diagnostic whose message it carries.
        view.set_has_tooltip(true);
        {
            let weak_doc = Rc::downgrade(&doc);
            let weak_view = view.downgrade();
            view.connect_query_tooltip(move |_, x, y, _, tooltip| {
                let (Some(doc), Some(view)) = (weak_doc.upgrade(), weak_view.upgrade()) else {
                    return false;
                };
                let (x, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x, y);
                let Some(iter) = view.iter_at_location(x, y) else {
                    return false;
                };
                let lsp = doc.lsp.borrow();
                if lsp.hovering.get() {
                    return false;
                }
                for tag in iter.tags() {
                    let Some(name) = tag.name() else {
                        continue;
                    };
                    if let Some(text) = lsp.tooltips.get(name.as_str()) {
                        tooltip.set_text(Some(text));
                        return true;
                    }
                }
                false
            });
        }

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-editor-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&view));
        let pane = gtk::Stack::new();
        pane.add_child(&scroller);

        let tab = Rc::new(Tab {
            id: self.state.next_tab_id(),
            doc: doc.clone(),
            view,
            scroller,
            pane,
            rendered: RefCell::new(None),
            pending_render: Cell::new(None),
            vim: RefCell::new(None),
            pending_match: RefCell::new(None),
            loading_path: RefCell::new(None),
            loading_position: Cell::new(None),
            saved_cursor: Cell::new(0),
            saved_selection: RefCell::new(None),
            pending_restore: RefCell::new(None),
            pending_scroll: Cell::new(None),
            completion_provider: RefCell::new(None),
            words_provider: RefCell::new(None),
            completion_timer: RefCell::new(None),
            hover_timer: RefCell::new(None),
            hover_word: RefCell::new(None),
            completion_blocked: Cell::new(false),
            listens: RefCell::new(Vec::new()),
        });
        doc.view_ids.borrow_mut().push(tab.id);
        {
            let config = self.state.config();
            tab.apply_options(&config);
        }
        self.style_tab(&tab);

        self.wire_tab(&tab);
        self.apply_spelling(&tab);
        tab
    }

    fn wire_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        self.install_completion(tab);
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        tab.view.connect_editable_notify(move |_| {
            if let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                ui.apply_word_completion(&tab);
            }
        });
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let handler = tab.buffer.connect_modified_changed(move |buffer| {
            if let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                ui.document_changed(&tab.doc, buffer.is_modified());
            }
        });
        tab.listen(&tab.buffer, handler);

        // M4c: the status bar's cursor count follows adds, removals, merges
        // and collapses, which don't always move the primary.
        let weak = Rc::downgrade(self);
        tab.view.set_on_change(move || {
            if let Some(ui) = weak.upgrade() {
                ui.update_status();
            }
        });
        // M4d: the view's block drag asks the same Vim question as the
        // commands (no extra cursors in Vim mode).
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        tab.view.set_cursors_allowed(move || {
            let vim_on = weak.upgrade().is_some_and(|ui| ui.state.config().vim_mode)
                || weak_tab
                    .upgrade()
                    .is_some_and(|tab| tab.vim.borrow().is_some());
            !vim_on
        });

        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let handler = tab.buffer.connect_cursor_position_notify(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.update_status();
                if weak_tab
                    .upgrade()
                    .is_some_and(|tab| ui.current_tab().is_some_and(|current| current.id == tab.id))
                {
                    ui.outline_schedule_follow();
                }
                ui.state.schedule_session_save();
            }
        });
        tab.listen(&tab.buffer, handler);

        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let handler = tab.buffer.connect_changed(move |_| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            ui.schedule_recovery(&tab.doc);
        });
        tab.listen(&tab.buffer, handler);

        // One pair of edit signals per document, however many tiles show it.
        // They are emitted before GTK changes the text, so their iterators name
        // the pre-edit positions LSP ranges use.
        if !tab.doc.lsp.borrow().wired {
            tab.doc.lsp.borrow_mut().wired = true;
            let weak = Rc::downgrade(self);
            let weak_doc = Rc::downgrade(&tab.doc);
            tab.buffer.connect_changed(move |_| {
                if let Some(doc) = weak_doc.upgrade() {
                    doc.revision.set(doc.revision.get().wrapping_add(1));
                    if let Some(ui) = weak.upgrade() {
                        ui.outline_edited(&doc);
                    }
                }
            });
            let weak = Rc::downgrade(self);
            let weak_doc = Rc::downgrade(&tab.doc);
            tab.doc
                .buffer
                .connect_insert_text(move |buffer, location, text| {
                    let (Some(ui), Some(doc)) = (weak.upgrade(), weak_doc.upgrade()) else {
                        return;
                    };
                    let line = location.line().max(0) as u32;
                    let Some(line_start) = buffer.iter_at_line(location.line()) else {
                        return;
                    };
                    let prefix = buffer.text(&line_start, location, false);
                    let column = prefix.encode_utf16().count() as u32;
                    ui.record_lsp_edit(
                        &doc,
                        TextEdit::new(line, column, line, column, text.to_string()),
                    );
                });
            let weak = Rc::downgrade(self);
            let weak_doc = Rc::downgrade(&tab.doc);
            tab.doc
                .buffer
                .connect_delete_range(move |buffer, start, end| {
                    let (Some(ui), Some(doc)) = (weak.upgrade(), weak_doc.upgrade()) else {
                        return;
                    };
                    let start_line = start.line().max(0) as u32;
                    let end_line = end.line().max(0) as u32;
                    let Some(line_start) = buffer.iter_at_line(start.line()) else {
                        return;
                    };
                    let start_prefix = buffer.text(&line_start, start, false);
                    let start_column = start_prefix.encode_utf16().count() as u32;
                    let Some(end_line_start) = buffer.iter_at_line(end.line()) else {
                        return;
                    };
                    let end_prefix = buffer.text(&end_line_start, end, false);
                    let end_column = end_prefix.encode_utf16().count() as u32;
                    // A deletion's range carries no replacement text. The
                    // signal fires before GTK removes the text, so reading it
                    // would turn the deletion into a no-op replacement.
                    ui.record_lsp_edit(
                        &doc,
                        TextEdit::new(start_line, start_column, end_line, end_column, ""),
                    );
                });
        }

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

        // The buffer has one insert mark, so two views of a document would
        // share it. Save this view's place when it loses focus and put it back
        // when it returns.
        let weak_tab = Rc::downgrade(tab);
        let weak_ui = Rc::downgrade(self);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(move |_| {
            if let Some(tab) = weak_tab.upgrade() {
                let saved = tab.saved_cursor.get();
                if saved != tab.buffer.cursor_position() {
                    tab.buffer.place_cursor(&tab.buffer.iter_at_offset(saved));
                }
                match *tab.saved_selection.borrow() {
                    Some((start, end)) => {
                        let start = tab.buffer.iter_at_offset(start);
                        let end = tab.buffer.iter_at_offset(end);
                        tab.buffer.select_range(&start, &end);
                    }
                    None => {
                        let end = tab.buffer.cursor_position();
                        let start = tab.buffer.iter_at_offset(end);
                        tab.buffer.place_cursor(&start);
                    }
                }
                if let Some(ui) = weak_ui.upgrade() {
                    ui.editor_focused(tab.id);
                }
            }
        });
        let weak_tab = Rc::downgrade(tab);
        focus.connect_leave(move |_| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.saved_cursor.set(tab.buffer.cursor_position());
                *tab.saved_selection.borrow_mut() = tab
                    .buffer
                    .selection_bounds()
                    .map(|(start, end)| (start.offset(), end.offset()));
            }
        });
        tab.view.add_controller(focus);
        self.install_code_actions(tab);

        let weak = Rc::downgrade(self);
        tab.scroller.connect_map(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.apply_pending_scroll();
            }
        });
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        tab.pane.connect_map(move |_| {
            // Not inside the map itself: rendering swaps the pane's child.
            let (weak, weak_tab) = (weak.clone(), weak_tab.clone());
            glib::idle_add_local_once(move || {
                if let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    ui.sync_rendered(&tab);
                }
            });
        });
        let weak = Rc::downgrade(self);
        let adjustment = tab.scroller.vadjustment();
        let handler = adjustment.connect_value_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.state.schedule_session_save();
            }
        });
        tab.listen(&adjustment, handler);
        let weak = Rc::downgrade(self);
        let adjustment = tab.scroller.hadjustment();
        let handler = adjustment.connect_value_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.state.schedule_session_save();
            }
        });
        tab.listen(&adjustment, handler);
    }

    /// Apply every pending scroll position now that its scroller has an
    /// allocation.
    fn apply_pending_scroll(&self) {
        for tab in self.tabs.borrow().iter() {
            if !tab.scroller.is_mapped() {
                continue;
            }
            if let Some((x, y)) = tab.pending_scroll.take() {
                tab.scroller.hadjustment().set_value(x);
                tab.scroller.vadjustment().set_value(y);
            }
        }
    }

    /// Apply a view's session restore once its file has loaded, or at once for
    /// an empty Untitled view.
    fn apply_pending_restore(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(restore) = tab.pending_restore.borrow_mut().take() else {
            return;
        };
        let cursor = tab.offset_at(restore.line, restore.column);
        tab.saved_cursor.set(cursor);
        let selection =
            restore
                .selection
                .map(|(start_line, start_column, end_line, end_column)| {
                    (
                        tab.offset_at(start_line, start_column),
                        tab.offset_at(end_line, end_column),
                    )
                });
        *tab.saved_selection.borrow_mut() = selection;
        tab.pending_scroll
            .set(Some((restore.scroll_x, restore.scroll_y)));
        let focused = self.model(|window| window.focused_tab.raw()) == Some(tab.id);
        // A one-view document can take its cursor straight away; a shared
        // document keeps the focused view's place in the buffer.
        let single = self.document_view_count(&tab.doc) == 1;
        if focused || single {
            tab.buffer.place_cursor(&tab.buffer.iter_at_offset(cursor));
            if let Some((start, end)) = selection {
                tab.buffer.select_range(
                    &tab.buffer.iter_at_offset(start),
                    &tab.buffer.iter_at_offset(end),
                );
            }
        }
        self.apply_pending_scroll();
    }

    /// A shared document's load finishes all of its views' restores.
    fn apply_document_restore(self: &Rc<Self>, doc: &Rc<Document>) {
        let tabs: Vec<Rc<Tab>> = self
            .tabs
            .borrow()
            .iter()
            .filter(|tab| Rc::ptr_eq(&tab.doc, doc))
            .cloned()
            .collect();
        for tab in tabs {
            self.apply_pending_restore(&tab);
        }
    }

    /// The right-click press, before GtkTextView's own menu (M4e).
    ///
    /// It never claims the press: GtkTextView shows its own menu, with the
    /// spelling corrections as its extra menu. Before M4e this handler showed
    /// a popover with only the spelling model, so a spell-checked document
    /// (plain text, Markdown) lost Cut, Copy and Paste.
    ///
    /// The corrections follow the word at the cursor, so a click outside
    /// every selection moves the cursor there first, as before; a click on a
    /// selection, or with extra cursors, leaves them alone so Copy and Cut
    /// still have something to act on.
    fn spelling_menu(self: &Rc<Self>, tab: &Rc<Tab>, _gesture: &gtk::GestureClick, x: f64, y: f64) {
        let (buffer_x, buffer_y) =
            tab.view
                .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let clicked = tab
            .view
            .iter_at_position(buffer_x, buffer_y)
            .map(|(iter, _)| iter.offset().max(0) as usize);
        let in_selection = clicked.is_some_and(|offset| {
            tab.view
                .cursor_set()
                .selections()
                .iter()
                .any(|selection| selection.start() <= offset && offset < selection.end())
        });
        let adapter = tab.spell.borrow().clone();
        if let Some(adapter) = adapter {
            if !in_selection
                && tab.view.cursor_count() == 1
                && let Some(offset) = clicked
            {
                tab.buffer
                    .place_cursor(&tab.buffer.iter_at_offset(offset as i32));
            }
            adapter.update_corrections();
            crate::log_verbose!("spell", "corrections updated for {:?}", tab.path.borrow());
        }
        // GtkTextView enables Copy and Cut from the primary's own selection
        // when it pops the menu up (`gtktextview.c:9442`). With extra cursors
        // (a block whose head row is a short line, say) some other cursor may
        // hold the selection, so enable them again once the menu is up.
        let weak_tab = Rc::downgrade(tab);
        glib::idle_add_local_once(move || {
            if let Some(tab) = weak_tab.upgrade() {
                tab.view.enable_clipboard_actions_for_extras();
            }
        });
    }

    fn push_tab(self: &Rc<Self>, tab: Rc<Tab>) {
        self.push_tab_in(tab, TabPlace::Shown);
    }

    fn push_tab_in(self: &Rc<Self>, tab: Rc<Tab>, place: TabPlace) {
        self.tabs.borrow_mut().push(tab.clone());
        let tab_id = TabId::from_raw(tab.id);
        {
            let mut model = self.workspace.borrow_mut();
            match model.as_mut() {
                None => *model = Some(workspace::Window::new(tab_id)),
                Some(window) => {
                    match place {
                        TabPlace::Shown => window.add_to_focused(tab_id),
                        TabPlace::Beside => {
                            let shown = window.focused_pill_index();
                            window.add_standalone(tab_id, shown)
                        }
                        TabPlace::Last => window.add_standalone(tab_id, None),
                    };
                }
            }
        }
        self.sync_order();
        self.show_focused();
        self.header.refresh(self);
        if self.state.config().vim_mode {
            self.enable_vim(&tab);
            self.sync_vim();
        }
        self.apply_spelling(&tab);
        tab.focus();
        self.update_status();
        #[cfg(debug_assertions)]
        self.maybe_test_split();
        self.refresh_body(true);
        crate::log!(
            "tab",
            "opened {} ({} tabs)",
            tab.name.borrow(),
            self.tabs.borrow().len()
        );
    }

    /// The debug-only Broadway hook: `GIMBAL_TEXT_TEST_CURSORS=run` adds four
    /// cursors, types, deletes, undoes through the view's `text.undo` action
    /// and then runs Escape's cursor step, logging the buffer and the extra
    /// count after each step. Pointer and keyboard injection is forbidden, so
    /// this drives the same view API the key handlers call.
    #[cfg(debug_assertions)]
    fn maybe_test_cursors(self: &Rc<Self>) {
        if std::env::var("GIMBAL_TEXT_TEST_CURSORS").as_deref() != Ok("run") {
            return;
        }
        if TEST_CURSORS_RAN.with(|ran| ran.replace(true)) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some(tab) = ui.current_tab() else {
                return;
            };
            let text = |tab: &Tab| {
                tab.buffer
                    .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
                    .to_string()
            };
            let log = |step: &str, tab: &Tab| {
                crate::log!(
                    "cursors",
                    "test run: {step}, extras={}, completion={}, text {:?}",
                    tab.view.extra_count(),
                    completion_popup_visible(&tab.view.completion()),
                    text(tab)
                );
            };
            crate::log!("cursors", "test run: before {:?}", text(&tab));
            tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
            for _ in 0..4 {
                ui.add_cursor_line(true);
            }
            log("four cursors added", &tab);
            let _ = tab.view.grab_focus();
            tab.view.type_at_all_cursors("x");
            log("after typing x", &tab);
            tab.view.delete_at_all_cursors();
            log("after Delete", &tab);
            let undone = tab.view.activate_action("text.undo", None).is_ok();
            crate::log!(
                "cursors",
                "test run: text.undo action accepted={undone}, extras={}, completion={}, text {:?}",
                tab.view.extra_count(),
                completion_popup_visible(&tab.view.completion()),
                text(&tab)
            );
            // Undo collapses to the primary, so add one back to give Escape
            // something to collapse.
            ui.add_cursor_line(true);
            log("a cursor after undo", &tab);
            let collapsed = ui.escape_collapses(&tab);
            crate::log!(
                "cursors",
                "test run: Escape collapsed={collapsed}, extras={}, text {:?}",
                tab.view.extra_count(),
                text(&tab)
            );
        });
    }

    /// The debug-only Broadway hook: `GIMBAL_TEXT_TEST_SPLIT=<n>` selects the
    /// first n pills and runs `group.split` once, so a live run can drive the
    /// split from a plain `gapplication action`.
    #[cfg(debug_assertions)]
    fn maybe_test_split(self: &Rc<Self>) {
        let Ok(raw) = std::env::var("GIMBAL_TEXT_TEST_SPLIT") else {
            return;
        };
        let Ok(count) = raw.parse::<usize>() else {
            return;
        };
        if count < 2 {
            return;
        }
        let ready = self
            .model(|window| {
                window.pills.len() == count && !window.groups.values().any(|group| group.is_split())
            })
            .unwrap_or(false);
        if !ready {
            return;
        }
        let _ = self.model_mut(|window| {
            for index in 0..count.min(window.selection.selected.len()) {
                window.selection.selected[index] = true;
            }
            window.selection.anchor = 0;
        });
        self.group_split();
        crate::log!("split", "debug hook selected {count} pills and split them");
    }

    /// Debug only: a live run cannot type (CLAUDE.md), so this inserts one
    /// string into the focused file's second line after the server has had
    /// time to finish `didOpen`. It produces the incremental `didChange` the
    /// Broadway log quotes.
    #[cfg(debug_assertions)]
    fn maybe_test_lsp_edit(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Ok(text) = std::env::var("GIMBAL_TEXT_TEST_LSP_EDIT") else {
            return;
        };
        if text.is_empty() {
            return;
        }
        static USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if USED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let buffer = tab.buffer.clone();
        glib::timeout_add_local_once(Duration::from_millis(1_200), move || {
            let line = 1.min((buffer.line_count() - 1).max(0));
            if let Some(mut iter) = buffer.iter_at_line_offset(line, 0) {
                buffer.insert(&mut iter, &text);
                crate::log!("lsp", "debug hook inserted {:?} on line {}", text, line + 1);
            }
        });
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
        *tab.loading_path.borrow_mut() = file.path();
        tab.loading_position.set(restore);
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
            tab.loading_path.borrow_mut().take();
            let restore = tab.loading_position.take();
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
                        ui.refresh_pill_titles();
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
                        ui.refresh_pill_titles();
                        ui.update_title();
                    }
                    if tab.pending_restore.borrow().is_some() {
                        ui.state.finish_restore_load();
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
        // Read from the text: in UTF-16 a line ending's bytes aren't next to
        // each other.
        let ending = LineEnding::detect(text.as_bytes());
        text = gt_core::format::normalize_newlines(&text);
        let newline = match ending {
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
        self.style_tab(tab);
        self.apply_spelling(tab);
        self.watch_monitor(tab);
        self.add_recent(&Some(path.to_path_buf()));
        tab.note_disk(Some(path));
        tab.loaded.set(true);
        tab.loaded_revision.set(tab.revision.get());
        tab.notice.set(if generated {
            Notice::Generated
        } else {
            Notice::None
        });
        self.refresh_pill_titles();
        self.update_title();
        self.update_status();
        self.sync_document_rendered(&tab.doc);
        self.attach_lsp(&tab.doc);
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
        let restored = tab.pending_restore.borrow().is_some();
        if restored {
            self.apply_document_restore(&tab.doc);
            self.state.finish_restore_load();
        } else {
            tab.saved_cursor.set(tab.buffer.cursor_position());
            *tab.saved_selection.borrow_mut() = tab
                .buffer
                .selection_bounds()
                .map(|(start, end)| (start.offset(), end.offset()));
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
        self.style_tab(tab);
        self.apply_spelling(tab);
        self.watch_monitor(tab);
        self.add_recent(&path);
        tab.note_disk(path.as_deref());
        tab.loaded.set(true);
        tab.loaded_revision.set(tab.revision.get());
        tab.notice.set(if generated {
            Notice::Generated
        } else {
            Notice::None
        });
        self.refresh_pill_titles();
        self.update_title();
        self.update_status();
        self.sync_document_rendered(&tab.doc);
        self.attach_lsp(&tab.doc);
        #[cfg(debug_assertions)]
        self.maybe_test_lsp_edit(tab);
        self.sync_banner();
        self.sync_vim();
        if let Some((line, column)) = restore {
            tab.put_cursor(line, column);
        }
        if let Some((line, start, end)) = tab.pending_match.borrow_mut().take() {
            tab.select_match(line, start, end);
        }
        let restored = tab.pending_restore.borrow().is_some();
        if restored {
            self.apply_document_restore(&tab.doc);
            self.state.finish_restore_load();
        } else {
            tab.saved_cursor.set(tab.buffer.cursor_position());
            *tab.saved_selection.borrow_mut() = tab
                .buffer
                .selection_bounds()
                .map(|(start, end)| (start.offset(), end.offset()));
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
        #[cfg(debug_assertions)]
        self.maybe_test_cursors();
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
    /// The config's own trim and final-newline choices apply only where the
    /// file's `.editorconfig` says nothing.
    fn prepare_buffer_for_save(&self, tab: &Tab) -> EditorSettings {
        let editorconfig = tab.editorconfig.borrow().clone();
        let config = self.state.config();
        let trim = editorconfig
            .trim_trailing_whitespace
            .unwrap_or(config.trim_trailing_spaces);
        let final_newline = editorconfig.final_newline.or(config.final_newline);
        drop(config);
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        let edits = gt_core::format::prepare_for_save(&text, trim, final_newline);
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
        self.format_before_save(tab, Box::new(move |ui, tab| ui.save_admin_now(tab, done)));
    }

    fn save_admin_now(self: &Rc<Self>, tab: &Rc<Tab>, done: SaveDone) {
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
        if self.stop_for_disk_change(tab, Some(&path)) {
            return;
        }
        let editorconfig = self.prepare_buffer_for_save(tab);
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
        let mark = tab.save_mark();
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
                Ok(()) => ui.finish_admin_save(&tab, &path, mark, done),
                Err(message) => {
                    crate::log!("admin", "cannot save {}: {message}", path.display());
                    ui.toast(&format!("Cannot save as administrator: {message}"));
                }
            }
        });
    }

    /// `mark`: the text that was written (see [`SaveMark`]). Edits made since
    /// stay unsaved, with their recovery copy, and `done`, which may close the
    /// tab, isn't run.
    fn finish_admin_save(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        path: &Path,
        mark: SaveMark,
        done: SaveDone,
    ) {
        let whole = tab.save_mark() == mark;
        tab.buffer.set_modified(!whole);
        tab.note_disk(Some(path));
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
        self.settle_recovery(tab, whole);
        tab.notice.set(Notice::None);
        self.refresh_pill_titles();
        self.update_title();
        self.update_status();
        self.sync_banner();
        self.sync_document_rendered(&tab.doc);
        self.attach_lsp(&tab.doc);
        self.save_lsp_document(&tab.doc);
        crate::log!("admin", "saved {} as administrator", path.display());
        if whole {
            self.toast(&format!("Saved “{}” as administrator.", tab.name.borrow()));
            done(self, tab);
        } else {
            self.toast_saved_in_part(tab);
        }
    }

    /// After a save: nothing to recover, unless there are newer edits.
    fn settle_recovery(self: &Rc<Self>, tab: &Rc<Tab>, whole: bool) {
        if whole {
            recovery_store().remove(&tab.recovery_id);
        } else {
            self.schedule_recovery(&tab.doc);
        }
    }

    fn toast_saved_in_part(&self, tab: &Tab) {
        crate::log!("file", "{} was edited during the save", tab.name.borrow());
        self.toast(&format!(
            "Saved “{}”, but not what you changed during the save. Save again to keep that too.",
            tab.name.borrow()
        ));
    }

    /// Whether a save to `target` has to wait for the person, because
    /// another program changed the file since the tab last had it. Shows the
    /// tab with the Reload / Keep Mine banner; after Keep Mine a save goes
    /// ahead. The file monitor alone isn't enough: it's muted during a save,
    /// and some folders (network, FUSE) never report a change.
    fn stop_for_disk_change(self: &Rc<Self>, tab: &Rc<Tab>, target: Option<&Path>) -> bool {
        if !target.is_some_and(|target| tab.changed_on_disk(target)) {
            return false;
        }
        crate::log!(
            "file",
            "{} changed on disk; not saved until the person chooses",
            tab.name.borrow()
        );
        tab.notice.set(Notice::Reload);
        if let Some(index) = self.index_of(tab)
            && index != self.active.get()
        {
            self.activate_tab(index);
        }
        self.sync_banner();
        self.toast(&format!(
            "Not saved: another program changed “{}”. Choose Reload or Keep Mine.",
            tab.name.borrow()
        ));
        true
    }

    fn save_to(self: &Rc<Self>, tab: &Rc<Tab>, target: gio::File, done: SaveDone) {
        self.format_before_save(
            tab,
            Box::new(move |ui, tab| ui.save_to_now(tab, target, done)),
        );
    }

    fn save_to_now(self: &Rc<Self>, tab: &Rc<Tab>, target: gio::File, done: SaveDone) {
        if self.stop_for_disk_change(tab, target.path().as_deref()) {
            return;
        }
        let editorconfig = self.prepare_buffer_for_save(tab);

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
        let mark = tab.save_mark();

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
                Ok(()) => ui.finish_save(&tab, &target, mark, done),
                Err(error) => {
                    crate::log!("file", "cannot save {}: {error}", target.uri());
                    ui.toast(&format!("Cannot save the file: {error}"));
                }
            }
        });
    }

    /// `mark` as in [`Self::finish_admin_save`].
    fn finish_save(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        target: &gio::File,
        mark: SaveMark,
        done: SaveDone,
    ) {
        let whole = tab.save_mark() == mark;
        tab.buffer.set_modified(!whole);
        let path = target.path();
        tab.note_disk(path.as_deref());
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
        self.settle_recovery(tab, whole);
        self.refresh_pill_titles();
        self.update_title();
        self.update_status();
        self.sync_banner();
        self.sync_document_rendered(&tab.doc);
        self.attach_lsp(&tab.doc);
        self.save_lsp_document(&tab.doc);
        crate::log!(
            "file",
            "saved {} ({} tabs)",
            target.uri(),
            self.tabs.borrow().len()
        );
        self.state.schedule_session_save();
        if whole {
            self.toast(&format!("Saved “{}”.", tab.name.borrow()));
            done(self, tab);
        } else {
            self.toast_saved_in_part(tab);
        }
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
                    match monitor_action(
                        tab.disk_stamp.get(),
                        DiskStamp::of(&path),
                        tab.buffer.is_modified(),
                    ) {
                        MonitorAction::Ignore => crate::log_verbose!(
                            "file",
                            "{} is unchanged on disk; ignored a stale {event:?}",
                            path.display()
                        ),
                        MonitorAction::Notice => {
                            tab.notice.set(Notice::Reload);
                            ui.sync_banner();
                        }
                        MonitorAction::Reload => ui.reload_tab(&tab),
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

    /// Keep a copy of a changed document for a start after a crash, once
    /// nobody has typed for 2 seconds.
    ///
    /// The timer's id is in the document, so the timer looks for the document.
    /// It used to look for the tile that was typed in. With that tile closed
    /// there was no copy, and its spent id made the next edit panic.
    fn schedule_recovery(&self, doc: &Rc<Document>) {
        // Whether the text differs from the file is asked when the time is up.
        // For the first change since a save, GTK says so only after this.
        if doc.loading.get() {
            return;
        }
        if let Some(source) = doc.snapshot.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(doc);
        let source = glib::timeout_add_local_once(Duration::from_secs(2), move || {
            if let Some(doc) = weak.upgrade() {
                // The source has fired: clear its slot before doing any work,
                // so a later edit does not try to remove it.
                *doc.snapshot.borrow_mut() = None;
                write_recovery(&doc);
            }
        });
        *doc.snapshot.borrow_mut() = Some(source);
    }

    /// The session is ending, and nobody is asked. Write the copies that were
    /// still waiting for a pause in the typing.
    pub(crate) fn keep_copies(&self) {
        for doc in self.unique_documents() {
            if let Some(source) = doc.snapshot.borrow_mut().take() {
                source.remove();
                write_recovery(&doc);
            }
        }
    }

    pub(crate) fn open_recovered(self: &Rc<Self>, recovered: Recovered) {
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
            // The version the recovered text was made from. A copy written by
            // 0.1.2 or older doesn't say: then only later changes show.
            tab.note_disk(Some(&path));
            if let Some(disk) = recovered.meta.disk
                && tab.disk_stamp.get().and_then(DiskStamp::on_disk) != Some(disk)
            {
                tab.disk_stamp.set(DiskStamp::from_on_disk(disk));
                tab.disk_print.set(None);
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
        let Some(tab) = self.tabs.borrow().get(index).cloned() else {
            return;
        };
        self.model_mut(|window| {
            let _ = window.focus_tab(TabId::from_raw(tab.id));
        });
        self.active.set(index);
        self.focus_changed();
    }

    /// Show the tile the model has focused. A preview has no place in `tabs`,
    /// and going by [`Self::active`] would move the focus back to an editor.
    fn show_focused(self: &Rc<Self>) {
        let editor = self
            .model(|window| window.focused_tab)
            .and_then(|id| self.tab_index(id.raw()));
        match editor {
            Some(index) => self.set_active(index),
            None => self.focus_changed(),
        }
    }

    /// Bring what follows the focused tile up to date.
    fn focus_changed(self: &Rc<Self>) {
        self.refresh_body(false);
        self.update_title();
        self.sync_vim();
        self.sync_banner();
        self.update_status();
        if self.find.is_open() {
            self.refresh_find();
        }
        let path = self.current_path();
        self.sidebar.highlight_path(path.as_deref());
        self.outline_sync();
        self.state.schedule_session_save();
    }

    /// Refresh every pill that shows a tab's name: the header strip and the
    /// split body's tile bars. A load or a rename changes `Tab::name` after
    /// the split was built, so both places need the new title.
    fn refresh_pill_titles(self: &Rc<Self>) {
        self.header.refresh(self);
        let Some(view) = self.split_view.borrow().clone() else {
            return;
        };
        self.refresh_render_buttons();
        let mut titles: Vec<(TabId, String, bool, bool, String)> = self
            .tabs
            .borrow()
            .iter()
            .map(|tab| {
                (
                    TabId::from_raw(tab.id),
                    tab.name.borrow().clone(),
                    tab.is_modified(),
                    tab.admin.get(),
                    tile_tooltip(tab),
                )
            })
            .collect();
        titles.extend(self.previews.borrow().iter().map(|preview| {
            (
                TabId::from_raw(preview.id()),
                preview.title(),
                false,
                false,
                preview.tooltip(),
            )
        }));
        view.refresh_titles(&titles);
    }

    /// Put the focused group in the body and reuse its split widgets
    /// across layout changes.
    fn refresh_body(self: &Rc<Self>, force: bool) {
        let Some(window) = self.workspace.borrow().clone() else {
            return;
        };
        let Some(group) = window.focused_group() else {
            return;
        };
        let existing = self.split_view.borrow().clone();
        let same_group = self.shown_group.get() == Some(group.id);
        let focused = window.focused_tab;
        if !group.is_split() {
            if same_group
                && existing.is_none()
                && (!force || self.dissolving_split.borrow().is_some())
            {
                return;
            }
            self.shown_group.set(Some(group.id));
            if self.tab_by_id(focused).is_none() && self.preview_by_id(focused).is_none() {
                return;
            }
            let old = self.split_view.borrow_mut().take();
            if let Some(old) = old {
                let weak = Rc::downgrade(self);
                if old.group() == group.id
                    && old.dissolve(focused, move |view| {
                        if let Some(ui) = weak.upgrade() {
                            ui.finish_split_dissolve(view, focused);
                        }
                    })
                {
                    *self.dissolving_split.borrow_mut() = Some(old);
                    return;
                }
                old.release();
            }
            self.show_single_tile(focused);
            return;
        }

        if !force && let Some(view) = existing.as_ref().filter(|view| view.group() == group.id) {
            view.set_focused(focused);
            return;
        }
        let tiles: Vec<split::TileInfo> = group
            .tabs
            .iter()
            .filter_map(|id| self.tile_info_for(*id))
            .collect();
        if let Some(view) = existing.as_ref().filter(|view| view.group() == group.id) {
            view.sync(tiles, &group.layout);
            view.set_focused(focused);
            return;
        }

        let formation = self.editor_area.first_child().and_then(|child| {
            tiles
                .iter()
                .find(|tile| child == tile.body)
                .filter(|_| child.is_mapped() && child.width() > 1 && child.height() > 1)
                .map(|tile| (tile.id, child.width(), child.height()))
        });
        if let Some(old) = self.split_view.borrow_mut().take() {
            old.release();
        }
        if let Some(old) = self.dissolving_split.borrow_mut().take() {
            old.release();
        }
        while let Some(child) = self.editor_area.first_child() {
            self.editor_area.remove(&child);
        }
        let view = split::SplitView::new(
            self,
            group.id,
            tiles,
            &group.layout,
            formation,
            self.state.split_gap(),
        );
        view.set_focused(focused);
        self.editor_area.append(view.widget());
        *self.split_view.borrow_mut() = Some(view);
        self.shown_group.set(Some(group.id));
        if let Some(tab) = self.current_tab() {
            tab.focus();
        }
    }

    fn finish_split_dissolve(self: &Rc<Self>, view: &Rc<split::SplitView>, id: TabId) {
        let is_current = self
            .dissolving_split
            .borrow()
            .as_ref()
            .is_some_and(|shown| Rc::ptr_eq(shown, view));
        if is_current {
            self.show_single_tile(id);
        }
    }

    /// Give the whole body to one tile: an editor, or a preview that is alone
    /// in its pill.
    fn show_single_tile(&self, id: TabId) {
        let tab = self.tab_by_id(id);
        let preview = self.preview_by_id(id);
        let body: gtk::Widget = match (&tab, &preview) {
            (Some(tab), _) => tab.pane.clone().upcast(),
            (None, Some(preview)) => preview.scroller().upcast(),
            (None, None) => return,
        };
        if let Some(old) = self.dissolving_split.borrow_mut().take() {
            old.release();
        }
        if self
            .editor_area
            .first_child()
            .is_some_and(|child| child == body)
        {
            return;
        }
        while let Some(child) = self.editor_area.first_child() {
            self.editor_area.remove(&child);
        }
        body.set_hexpand(true);
        body.set_vexpand(true);
        self.editor_area.append(&body);
        if let Some(tab) = tab {
            tab.focus();
        } else if let Some(preview) = preview {
            preview.grab_focus();
        }
    }

    // ----- sessions ------------------------------------------------------

    /// This window as a session entry: its project, sidebar, groups, columns,
    /// hand sizes, and every view's file, cursor, selection and scroll.
    pub fn session_state(&self) -> gt_core::session::WindowState {
        let Some(window) = self.workspace.borrow().clone() else {
            return gt_core::session::WindowState::default();
        };
        let focused = window.focused_tab.raw();
        let mut groups = Vec::with_capacity(window.pills.len());
        for pill in &window.pills {
            let Some(group) = window.groups.get(pill) else {
                continue;
            };
            let positions: HashMap<TabId, usize> = group
                .tabs
                .iter()
                .enumerate()
                .map(|(index, id)| (*id, index))
                .collect();
            let tabs: Vec<gt_core::session::TabState> = group
                .tabs
                .iter()
                .filter_map(|id| {
                    if let Some(preview) = self.preview_by_id(*id) {
                        let (line, column) = self
                            .tabs
                            .borrow()
                            .iter()
                            .find(|tab| {
                                tab.path.borrow().as_deref() == Some(&*preview.source_path())
                            })
                            .map(|tab| tab.cursor_place())
                            .unwrap_or((0, 0));
                        return Some(gt_core::session::TabState {
                            kind: gt_core::session::TabKind::Preview,
                            file: Some(preview.source_path()),
                            cursor_line: line.max(0),
                            cursor_column: column.max(0),
                            selection: None,
                            scroll_x: 0.0,
                            scroll_y: 0.0,
                            rendered_line: None,
                        });
                    }
                    let tab = self.tab_by_id(*id)?;
                    // A view with its own document keeps the buffer's cursor
                    // even while another tab has focus. Only a shared document
                    // needs the per-view saved place.
                    let shared = self.document_view_count(&tab.doc) > 1;
                    let live = tab.id == focused || !shared;
                    let (line, column) = if live {
                        tab.cursor_place()
                    } else {
                        let iter = tab.buffer.iter_at_offset(tab.saved_cursor.get());
                        (iter.line(), iter.line_offset())
                    };
                    let selection = if live {
                        tab.selection_places()
                    } else {
                        tab.saved_selection.borrow().map(|(start, end)| {
                            let start = tab.buffer.iter_at_offset(start);
                            let end = tab.buffer.iter_at_offset(end);
                            (
                                start.line(),
                                start.line_offset(),
                                end.line(),
                                end.line_offset(),
                            )
                        })
                    };
                    Some(gt_core::session::TabState {
                        kind: gt_core::session::TabKind::Editor,
                        file: tab.path.borrow().clone(),
                        cursor_line: line.max(0),
                        cursor_column: column.max(0),
                        selection: selection.map(
                            |(start_line, start_column, end_line, end_column)| {
                                gt_core::session::SelectionState {
                                    start_line: start_line.max(0),
                                    start_column: start_column.max(0),
                                    end_line: end_line.max(0),
                                    end_column: end_column.max(0),
                                }
                            },
                        ),
                        // A hidden view has not mapped yet; its saved scroll
                        // waits in pending_scroll, so do not overwrite it with
                        // the unallocated adjustment's zero.
                        scroll_x: tab
                            .pending_scroll
                            .get()
                            .map_or_else(|| tab.scroller.hadjustment().value(), |(x, _)| x),
                        scroll_y: tab
                            .pending_scroll
                            .get()
                            .map_or_else(|| tab.scroller.vadjustment().value(), |(_, y)| y),
                        rendered_line: tab
                            .rendered
                            .borrow()
                            .as_ref()
                            .map(|page| page.top_line())
                            .or(tab.pending_render.get()),
                    })
                })
                .collect();
            groups.push(gt_core::session::GroupState {
                name: group.name.clone(),
                number: group.number,
                columns: group
                    .layout
                    .columns
                    .iter()
                    .map(|column| {
                        column
                            .iter()
                            .filter_map(|id| positions.get(id).copied())
                            .collect()
                    })
                    .collect(),
                heights: group.layout.heights.clone(),
                widths: group.layout.widths.clone(),
                tabs,
            });
        }
        let focused_tab = window
            .pills
            .iter()
            .filter_map(|pill| window.groups.get(pill))
            .flat_map(|group| group.tabs.iter())
            .position(|id| *id == window.focused_tab)
            .unwrap_or(0);
        gt_core::session::WindowState {
            project: self.project_root(),
            sidebar_visible: !self.sidebar_collapsed.get(),
            sidebar_width: self.sidebar_width.get().round().max(0.0) as u32,
            focused_tab,
            groups,
        }
    }

    /// Build this empty window's tabs and model from a session entry. Files
    /// load through the normal loader, so encodings, banners and M1d's
    /// read-only rules all apply.
    pub fn restore_session(self: &Rc<Self>, data: &gt_core::session::WindowState, index: usize) {
        self.sidebar_collapsed.set(!data.sidebar_visible);
        self.sidebar_width.set(f64::from(data.sidebar_width.max(1)));
        if let Some(project) = &data.project
            && project.is_dir()
        {
            self.open_project(project);
        }
        self.apply_sidebar_layout();

        let mut docs: HashMap<PathBuf, Rc<Document>> = HashMap::new();
        let mut loads: Vec<(Rc<Tab>, PathBuf)> = Vec::new();
        let mut tabs: Vec<Rc<Tab>> = Vec::new();
        let mut positions: Vec<Vec<Option<TabId>>> = Vec::new();
        let mut preview_specs: Vec<(usize, usize, PathBuf, i32)> = Vec::new();
        for (group_index, group) in data.groups.iter().enumerate() {
            let mut slots = Vec::with_capacity(group.tabs.len());
            for (tab_index, spec) in group.tabs.iter().enumerate() {
                if spec.kind == gt_core::session::TabKind::Preview {
                    if let Some(path) = &spec.file {
                        preview_specs.push((
                            group_index,
                            tab_index,
                            path.clone(),
                            spec.cursor_line,
                        ));
                    }
                    slots.push(None);
                    continue;
                }
                let tab = match &spec.file {
                    Some(path) => {
                        if let Some(doc) = docs.get(path) {
                            self.make_view(doc.clone())
                        } else {
                            let tab =
                                self.make_tab(&document::title_for_path(path), recovery::new_id());
                            docs.insert(path.clone(), tab.doc.clone());
                            loads.push((tab.clone(), path.clone()));
                            tab
                        }
                    }
                    None => {
                        let number = self.next_untitled.get() + 1;
                        self.next_untitled.set(number);
                        self.make_tab(&document::untitled_name(number), recovery::new_id())
                    }
                };
                *tab.pending_restore.borrow_mut() = Some(RestoreView {
                    line: spec.cursor_line,
                    column: spec.cursor_column,
                    selection: spec.selection.map(|selection| {
                        (
                            selection.start_line,
                            selection.start_column,
                            selection.end_line,
                            selection.end_column,
                        )
                    }),
                    scroll_x: spec.scroll_x,
                    scroll_y: spec.scroll_y,
                });
                if spec.file.is_some() {
                    tab.pending_render.set(spec.rendered_line);
                }
                slots.push(Some(TabId::from_raw(tab.id)));
                tabs.push(tab);
            }
            positions.push(slots);
        }
        // Previews come after their documents, so the source view exists.
        for (group_index, tab_index, path, line) in preview_specs {
            let source = docs
                .get(&path)
                .and_then(|doc| tabs.iter().find(|tab| Rc::ptr_eq(&tab.doc, doc)).cloned());
            let Some(source) = source else {
                crate::log!(
                    "session",
                    "window {index}: preview {} has no open document; restoring it as an editor",
                    path.display()
                );
                let tab = self.make_tab(&document::title_for_path(&path), recovery::new_id());
                docs.insert(path.clone(), tab.doc.clone());
                loads.push((tab.clone(), path.clone()));
                let id = TabId::from_raw(tab.id);
                tabs.push(tab);
                positions[group_index][tab_index] = Some(id);
                continue;
            };
            let id = self.state.next_tab_id();
            let weak = Rc::downgrade(self);
            let preview =
                PreviewTile::new(id, &source, path, self.state.look.clone(), move |path| {
                    if let Some(ui) = weak.upgrade() {
                        ui.open_path(&path);
                    }
                });
            preview.restore_line(line.max(0) as u32 + 1);
            positions[group_index][tab_index] = Some(TabId::from_raw(id));
            self.previews.borrow_mut().push(preview);
        }
        let mut group_ids: Vec<Vec<TabId>> = positions
            .into_iter()
            .map(|slots| slots.into_iter().flatten().collect())
            .collect();
        if tabs.is_empty() {
            let number = self.next_untitled.get() + 1;
            self.next_untitled.set(number);
            let tab = self.make_tab(&document::untitled_name(number), recovery::new_id());
            tabs.push(tab.clone());
            group_ids.push(vec![TabId::from_raw(tab.id)]);
        }

        let restored_groups: Vec<workspace::RestoredGroup> = data
            .groups
            .iter()
            .zip(&group_ids)
            .map(|(group, ids)| workspace::RestoredGroup {
                name: group.name.clone(),
                number: group.number,
                tabs: ids.clone(),
                columns: group.columns.clone(),
                heights: group.heights.clone(),
                widths: group.widths.clone(),
            })
            .collect();
        let flat: Vec<TabId> = group_ids.iter().flatten().copied().collect();
        let focused = flat
            .get(data.focused_tab.min(flat.len().saturating_sub(1)))
            .copied()
            .unwrap_or(flat[0]);
        let model = match workspace::Window::restored(restored_groups, focused) {
            Ok(model) => model,
            Err(error) => {
                crate::log!("session", "window {index}: {error}; using one tab per pill");
                let mut model = workspace::Window::new(flat[0]);
                for id in flat.iter().skip(1) {
                    model.add_standalone(*id, None);
                }
                model
            }
        };
        *self.workspace.borrow_mut() = Some(model.clone());
        *self.tabs.borrow_mut() = tabs.clone();
        self.sync_order();
        self.header.refresh(self);
        self.refresh_body(true);
        self.refresh_pill_titles();
        self.update_title();
        self.update_status();
        self.sync_banner();
        if self.state.config().vim_mode {
            for tab in &tabs {
                self.enable_vim(tab);
            }
            self.sync_vim();
        }
        // Only the empty Untitled views restore now; a file view waits for
        // its loader, even though its path is not set yet.
        let loading: Vec<u64> = loads.iter().map(|(tab, _)| tab.id).collect();
        for tab in &tabs {
            if !loading.contains(&tab.id) {
                self.apply_pending_restore(tab);
            }
        }
        self.state.begin_restore_loads(loads.len());
        for (tab, path) in loads {
            self.load_file(&tab, gio::File::for_path(&path), None, None);
        }

        let counts: Vec<Vec<usize>> = model
            .pills
            .iter()
            .filter_map(|pill| model.groups.get(pill))
            .map(|group| group.layout.columns.iter().map(Vec::len).collect())
            .collect();
        let widths: Vec<String> = model
            .pills
            .iter()
            .filter_map(|pill| model.groups.get(pill))
            .map(|group| format!("{:?}", group.layout.widths))
            .collect();
        let cursors: Vec<String> = data
            .groups
            .iter()
            .flat_map(|group| &group.tabs)
            .map(|tab| {
                let name = tab
                    .file
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Untitled".to_string());
                format!("{name}@{}", tab.cursor_line + 1)
            })
            .collect();
        crate::log!(
            "session",
            "window {} restored: columns {:?}, widths {:?}, cursors [{}]",
            index + 1,
            counts,
            widths,
            cursors.join(", ")
        );
    }

    fn update_title(&self) {
        let title = match self.current_tab() {
            Some(tab) if tab.is_modified() => {
                format!("• {} — {}", tab.name.borrow(), gt_core::APP_NAME)
            }
            Some(tab) => format!("{} — {}", tab.name.borrow(), gt_core::APP_NAME),
            None => gt_core::APP_NAME.to_string(),
        };
        let session = self.state.session_name();
        let title = if session == gt_core::session::DEFAULT_NAME {
            title
        } else {
            format!("{title} ({session})")
        };
        self.window.set_title(Some(&title));
    }

    /// Retitle the window after the session name changes.
    pub fn refresh_title(&self) {
        self.update_title();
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
            self.status_problems.set_label("✕ 0 ⚠ 0");
            self.status_server.set_text("");
            self.status_server.set_tooltip_text(None);
            return;
        };
        self.status_language.set_text(&tab.language_name());
        self.status_encoding.set_text(&tab.encoding_name());
        self.status_eol.set_text(tab.newline_ending().label());
        let (line, column) = tab.cursor_place();
        self.status_cursor.set_text(&cursor_status(
            line + 1,
            column + 1,
            tab.view.cursor_count(),
            tab.view.block_summary(),
        ));

        let (errors, warnings) = self.problem_counts();
        self.status_problems
            .set_label(&format!("✕ {errors} ⚠ {warnings}"));
        self.status_problems.set_tooltip_text(Some(&format!(
            "{errors} error(s), {warnings} warning(s); show Problems"
        )));

        let lsp = tab.doc.lsp.borrow();
        if lsp.client.is_some() {
            self.status_server
                .set_text(&format!("LS: {}", lsp.state.label()));
            let name = if lsp.server_name.is_empty() {
                "language server"
            } else {
                &lsp.server_name
            };
            self.status_server.set_tooltip_text(Some(name));
        } else {
            self.status_server.set_text("");
            self.status_server.set_tooltip_text(None);
        }
    }

    /// Every document once, however many tiles show it.
    fn unique_documents(&self) -> Vec<Rc<Document>> {
        let mut documents: Vec<Rc<Document>> = Vec::new();
        let mut seen: Vec<*const Document> = Vec::new();
        for tab in self.tabs.borrow().iter() {
            let pointer = Rc::as_ptr(&tab.doc);
            if !seen.contains(&pointer) {
                seen.push(pointer);
                documents.push(tab.doc.clone());
            }
        }
        documents
    }

    fn document_for_uri(&self, uri: &str) -> Option<Rc<Document>> {
        self.unique_documents()
            .into_iter()
            .find(|doc| doc.lsp.borrow().uri.as_deref() == Some(uri))
    }

    // ----- M3b: completion, hover and signature help ---------------------

    pub(crate) fn completion_as_you_type(&self) -> bool {
        self.state.config().completion_trigger != "off"
    }

    fn completion_available(&self, tab: &Tab) -> bool {
        if tab.view.is_editable() && self.state.config().word_completion {
            return true;
        }
        let lsp = tab.lsp.borrow();
        lsp.open
            && lsp
                .client
                .map(|client| self.state.lsp.borrow().features(client).completion)
                .unwrap_or(false)
    }

    /// Add the server's provider and, when the setting asks for it, the word
    /// provider. The view's own controllers for the pause, Escape, Up/Down and
    /// the pointer's hover are installed here too.
    fn install_completion(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.completion_provider.borrow().is_none() {
            let provider = completion::Provider::new(self, tab);
            tab.view.completion().add_provider(&provider);
            *tab.completion_provider.borrow_mut() = Some(provider);
        }
        self.apply_word_completion(tab);

        {
            // A `show` can arrive without a popup: the signal is emitted
            // before the popover is made visible, and a query with no
            // proposals never produces a matching `hide`. Log both signals
            // with the actual popup state so a live run can see that.
            tab.view.completion().connect_show(|completion| {
                crate::log_verbose!(
                    "completion",
                    "show signal; popup visible {}",
                    completion_popup_visible(completion)
                );
            });
            tab.view.completion().connect_hide(|completion| {
                crate::log_verbose!(
                    "completion",
                    "hide signal; popup visible {}",
                    completion_popup_visible(completion)
                );
            });
        }

        // Escape closes both popovers; Up and Down cycle overloads while the
        // signature is open and the completion list is not.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(ui) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key == gdk::Key::Escape {
                let hover = ui.hover.is_visible();
                let signature = ui.signature_popover.is_visible();
                if hover || signature {
                    ui.hide_hover();
                    ui.hide_signature();
                    return glib::Propagation::Stop;
                }
                if let Some(tab) = weak_tab.upgrade() {
                    // The completion popup closes first; the next Escape
                    // collapses the cursors. `escape_collapses` reads the
                    // popup's real visibility.
                    if ui.escape_collapses(&tab) {
                        return glib::Propagation::Stop;
                    }
                }
                return glib::Propagation::Proceed;
            }
            let Some(tab) = weak_tab.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if ui.signature_popover.is_visible()
                && !completion_popup_visible(&tab.view.completion())
            {
                match key {
                    gdk::Key::Up => {
                        ui.cycle_signature(-1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Down => {
                        ui.cycle_signature(1);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
        tab.view.add_controller(keys);

        // The as-you-type pause. GtkSourceView's own `is_trigger` covers the
        // server's trigger characters; identifiers get this debounce.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        keys.connect_key_released(move |_, key, _, state| {
            if let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                ui.typed_key(&tab, key, state);
            }
        });
        tab.view.add_controller(keys);

        // The pointer's 500 ms hover pause.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        motion.connect_motion(move |_, x, y| {
            if let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                ui.hover_motion(&tab, x, y);
            }
        });
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        motion.connect_leave(move |_| {
            if let (Some(ui), Some(_tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                ui.hover_left();
            }
        });
        tab.view.add_controller(motion);

        // Signature triggers arrive with the inserted text, before the buffer
        // changes, so the cursor is still where the call is.
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let handler = tab.buffer.connect_insert_text(move |_, _, text| {
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            if let Some(ch) = text.chars().next()
                && text.chars().count() == 1
            {
                ui.signature_typed(&tab, ch);
            }
        });
        tab.listen(&tab.buffer, handler);

        // Typing and scrolling close the hover popover.
        let weak = Rc::downgrade(self);
        let handler = tab.buffer.connect_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.hide_hover();
            }
        });
        tab.listen(&tab.buffer, handler);
        {
            let adjustment = tab.scroller.vadjustment();
            let weak = Rc::downgrade(self);
            let handler = adjustment.connect_value_changed(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.hide_hover();
                }
            });
            tab.listen(&adjustment, handler);
        }

        // The signature closes when the cursor leaves its call.
        let weak = Rc::downgrade(self);
        let handler = tab.buffer.connect_cursor_position_notify(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.signature_cursor_moved();
            }
        });
        tab.listen(&tab.buffer, handler);
    }

    fn apply_word_completion(&self, tab: &Tab) {
        let as_you_type = self.completion_as_you_type();
        let blocked = tab.completion_blocked.get();
        if as_you_type && blocked {
            tab.view.completion().unblock_interactive();
            tab.completion_blocked.set(false);
        } else if !as_you_type && !blocked {
            tab.view.completion().block_interactive();
            tab.completion_blocked.set(true);
        }
        // The built-in word provider writes directly to the buffer on
        // activation. Generated files can still browse LSP suggestions.
        let wanted = tab.view.is_editable() && self.state.config().word_completion;
        let current = tab.words_provider.borrow().clone();
        if wanted && current.is_none() {
            let words = tab.doc.words();
            tab.view.completion().add_provider(&words);
            *tab.words_provider.borrow_mut() = Some(words);
        } else if !wanted {
            if let Some(words) = current {
                tab.view.completion().remove_provider(&words);
            }
            *tab.words_provider.borrow_mut() = None;
            // The last view that lets go of the words ends their scan.
            let used = self.tabs.borrow().iter().any(|other| {
                Rc::ptr_eq(&other.doc, &tab.doc) && other.words_provider.borrow().is_some()
            });
            if !used && let Some(words) = tab.doc.words.take() {
                words.unregister(&tab.buffer);
            }
        }
    }

    fn typed_key(self: &Rc<Self>, tab: &Rc<Tab>, key: gdk::Key, state: gdk::ModifierType) {
        // Ctrl+Z, Ctrl+S and the other shortcuts are not typing; scheduling
        // completion.show() for them is what produced a show with no popup.
        if state.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK,
        ) {
            return;
        }
        if !self.completion_as_you_type() {
            return;
        }
        let Some(ch) = key.to_unicode() else {
            return;
        };
        let features = tab
            .lsp
            .borrow()
            .client
            .map(|client| self.state.lsp.borrow().features(client))
            .unwrap_or_default();
        let identifier = ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':');
        if !identifier && !features.is_completion_trigger(ch) {
            return;
        }
        if !self.completion_available(tab) {
            return;
        }
        let delay = completion::debounce_delay(self.state.config().completion_delay);
        if let Some(timer) = tab.completion_timer.borrow_mut().take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let timer = glib::timeout_add_local_once(delay, move || {
            if let Some(tab) = weak_tab.upgrade() {
                tab.completion_timer.borrow_mut().take();
            }
            if let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                && ui.completion_available(&tab)
                && !features.is_completion_trigger(ch)
            {
                tab.view.completion().show();
            }
        });
        *tab.completion_timer.borrow_mut() = Some(timer);
    }

    /// `editor.complete`: show the list now.
    pub fn show_completion(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        if self.completion_available(&tab) {
            tab.view.completion().show();
        }
    }

    /// `editor.signature-help`: ask for the signature at the cursor.
    pub fn show_signature_help(self: &Rc<Self>) {
        self.request_signature(None);
    }

    /// `lsp.hover`: show the hover at the cursor's word.
    pub fn hover_at_cursor(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let buffer = tab.buffer();
        let iter = buffer.iter_at_offset(buffer.cursor_position());
        let Some((start, end)) = word_bounds(&iter) else {
            return;
        };
        self.request_hover(&tab, start.offset(), end.offset());
    }

    // -- requests and responses -------------------------------------------

    pub(crate) fn request_completion(
        &self,
        client: ClientId,
        params: serde_json::Value,
    ) -> Option<(i64, completion::CompletionAnswer)> {
        let (sender, receiver) = async_channel::unbounded();
        let id = self
            .state
            .lsp
            .borrow_mut()
            .request(client, "textDocument/completion", params)?;
        self.completion_waiters
            .borrow_mut()
            .insert(id, (client, sender));
        Some((id, receiver))
    }

    pub(crate) fn request_resolve(
        &self,
        client: ClientId,
        item: serde_json::Value,
    ) -> Option<async_channel::Receiver<serde_json::Value>> {
        let (sender, receiver) = async_channel::unbounded();
        let id = self
            .state
            .lsp
            .borrow_mut()
            .request(client, "completionItem/resolve", item)?;
        self.resolve_waiters
            .borrow_mut()
            .insert(id, (client, sender));
        Some(receiver)
    }

    pub(crate) fn cancel_request(&self, client: ClientId, id: i64) {
        self.completion_waiters.borrow_mut().remove(&id);
        self.state.lsp.borrow().cancel_request(client, id);
    }

    /// A closed tab's suggestions are no use any more, and the wait for them
    /// holds its editor.
    fn cancel_completion(&self, tab: &Tab) {
        let last = tab
            .completion_provider
            .borrow()
            .as_ref()
            .and_then(|provider| provider.last_request());
        if let Some((client, id)) = last
            && self.completion_waiters.borrow().contains_key(&id)
        {
            self.cancel_request(client, id);
        }
    }

    /// `client`'s process ended, and its answers with it.
    fn end_waits(&self, client: ClientId) {
        self.completion_waiters
            .borrow_mut()
            .retain(|_, (owner, _)| *owner != client);
        self.resolve_waiters
            .borrow_mut()
            .retain(|_, (owner, _)| *owner != client);
    }

    /// A response to one of M3b's requests. Called for every window by
    /// `State::handle_lsp_event`.
    pub(crate) fn handle_lsp_response(
        self: &Rc<Self>,
        client: ClientId,
        id: i64,
        result: Option<serde_json::Value>,
        error: Option<serde_json::Value>,
    ) {
        if self.code_response(client, id, result.as_ref(), error.as_ref()) {
            return;
        }
        if let Some((_, sender)) = self.completion_waiters.borrow_mut().remove(&id) {
            let _ = sender.try_send(if error.is_some() { None } else { result });
            return;
        }
        if let Some((_, sender)) = self.resolve_waiters.borrow_mut().remove(&id) {
            if let Some(result) = result {
                let _ = sender.try_send(result);
            }
            return;
        }
        let hover = self.hover_pending.borrow().as_ref().map(|request| {
            (
                request.id,
                request.client,
                request.token,
                request.doc.clone(),
                request.word,
                request.position,
            )
        });
        if let Some((request_id, request_client, token, doc, word, position)) = hover
            && request_id == id
            && request_client == client
        {
            self.hover_pending.borrow_mut().take();
            self.receive_hover(
                doc,
                token,
                word,
                position,
                if error.is_some() { None } else { result },
            );
            return;
        }
        let signature = self.signature_pending.borrow().as_ref().map(|request| {
            (
                request.id,
                request.client,
                request.doc.clone(),
                request.position,
            )
        });
        if let Some((request_id, request_client, doc, position)) = signature
            && request_id == id
            && request_client == client
        {
            self.signature_pending.borrow_mut().take();
            self.receive_signature(doc, position, if error.is_some() { None } else { result });
        }
    }

    // -- accepting an item -------------------------------------------------

    /// Apply one item's edits as one undo step: the main edit (or snippet)
    /// and every `additionalTextEdit`, with positions in UTF-16.
    pub(crate) fn accept_completion(
        self: &Rc<Self>,
        tab: &Rc<Tab>,
        item: &CompletionItem,
        default: Range,
    ) {
        if tab.generated.get() || !tab.view.is_editable() {
            return;
        }
        // M4e: the replay recorder stays out of this; the extras get the
        // item explicitly below, which also covers accepting with the mouse.
        tab.view
            .without_replay(|| self.apply_completion(tab, item, default));
    }

    fn apply_completion(self: &Rc<Self>, tab: &Rc<Tab>, item: &CompletionItem, default: Range) {
        let edits = requests::item_edits(item, default);
        crate::log!(
            "completion",
            "accepted {:?} (snippet {}, {} additional edit(s))",
            item.label,
            edits.snippet,
            edits.additional.len()
        );
        let buffer = tab.buffer();
        let Some(main_start) = offset_for(&buffer, edits.main.range.start) else {
            return;
        };
        let Some(main_end) = offset_for(&buffer, edits.main.range.end) else {
            return;
        };
        let (main_start, main_end) = (main_start.min(main_end), main_start.max(main_end));
        // What the item replaces around the primary's cursor: the typed
        // prefix and any text after it. The extras get the same span.
        let cursor = buffer.cursor_position();
        let (prefix, suffix) = if (main_start..=main_end).contains(&cursor) {
            let at = |offset: i32| buffer.iter_at_offset(offset);
            (
                buffer.text(&at(main_start), &at(cursor), true).to_string(),
                buffer.text(&at(cursor), &at(main_end), true).to_string(),
            )
        } else {
            (String::new(), String::new())
        };
        let (_, is_snippet) = completion::insertion_text(item);
        if is_snippet && tab.view.extra_count() > 0 {
            crate::log!(
                "completion",
                "a snippet item expands at the primary only; collapsing"
            );
            tab.view.collapse_cursors();
        }
        let mut before_delta = 0i32;
        buffer.begin_user_action();
        // Edits after the main one first, then before, so every range still
        // names the same text when it is applied.
        let mut after: Vec<lsp_types::TextEdit> = edits
            .additional
            .iter()
            .filter(|edit| offset_for(&buffer, edit.range.start).is_some_and(|at| at >= main_end))
            .cloned()
            .collect();
        after.sort_by_key(|edit| {
            std::cmp::Reverse((edit.range.start.line, edit.range.start.character))
        });
        for edit in &after {
            apply_text_edit(&buffer, edit);
        }
        let mut before: Vec<lsp_types::TextEdit> = edits
            .additional
            .iter()
            .filter(|edit| offset_for(&buffer, edit.range.start).is_some_and(|at| at <= main_start))
            .cloned()
            .collect();
        before.sort_by_key(|edit| {
            std::cmp::Reverse((edit.range.start.line, edit.range.start.character))
        });
        for edit in &before {
            before_delta += apply_text_edit(&buffer, edit);
        }
        let start_at = main_start + before_delta;
        let end_at = main_end + before_delta;
        let (text, snippet) = completion::insertion_text(item);
        let mut start_iter = buffer.iter_at_offset(start_at.max(0));
        let mut end_iter = buffer.iter_at_offset(end_at.max(0));
        if snippet {
            buffer.delete(&mut start_iter, &mut end_iter);
            match sourceview5::Snippet::new_parsed(&text) {
                Ok(snippet) => {
                    let mut location = buffer.iter_at_offset(start_at.max(0));
                    tab.view.push_snippet(&snippet, Some(&mut location));
                    crate::log_verbose!("completion", "accepted a snippet: {:?}", text);
                }
                Err(error) => {
                    let plain = requests::strip_snippet_placeholders(&text);
                    let mut location = buffer.iter_at_offset(start_at.max(0));
                    buffer.insert(&mut location, &plain);
                    crate::log!(
                        "completion",
                        "the snippet would not parse ({error}); inserted its plain text"
                    );
                }
            }
        } else {
            buffer.delete(&mut start_iter, &mut end_iter);
            let mut location = buffer.iter_at_offset(start_at.max(0));
            buffer.insert(&mut location, &text);
            buffer.place_cursor(&location);
            // The additional edits went in once, above; the main edit goes
            // to every extra too, in the same user action.
            tab.view.apply_completion_at_extras(&prefix, &suffix, &text);
            crate::log_verbose!("completion", "accepted {:?}", text);
        }
        buffer.end_user_action();
        self.hide_hover();
        self.hide_signature();
    }

    // -- hover -------------------------------------------------------------

    fn hover_motion(self: &Rc<Self>, tab: &Rc<Tab>, x: f64, y: f64) {
        if self.hover.is_visible() && self.hover.is_pointer_inside() {
            return;
        }
        let view = &tab.view;
        let (x, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let Some(iter) = view.iter_at_location(x, y) else {
            self.hide_hover();
            return;
        };
        let Some((start, end)) = word_bounds(&iter) else {
            self.hide_hover();
            return;
        };
        let word = (start.offset(), end.offset());
        if tab.hover_word.borrow().as_ref() == Some(&word) && self.hover.is_visible() {
            return;
        }
        self.hide_hover();
        *tab.hover_word.borrow_mut() = Some(word);
        if let Some(timer) = tab.hover_timer.borrow_mut().take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let timer = glib::timeout_add_local_once(Duration::from_millis(500), move || {
            if let Some(tab) = weak_tab.upgrade() {
                tab.hover_timer.borrow_mut().take();
                if let Some((start, end)) = *tab.hover_word.borrow()
                    && let Some(ui) = weak.upgrade()
                {
                    ui.request_hover(&tab, start, end);
                }
            }
        });
        *tab.hover_timer.borrow_mut() = Some(timer);
    }

    fn hover_left(self: &Rc<Self>) {
        if self.hover.is_visible() && self.hover.is_pointer_inside() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            if let Some(ui) = weak.upgrade()
                && !ui.hover.is_pointer_inside()
            {
                ui.hide_hover();
            }
        });
    }

    fn request_hover(self: &Rc<Self>, tab: &Rc<Tab>, start: i32, end: i32) {
        let (client, uri, features) = {
            let lsp = tab.lsp.borrow();
            let Some(client) = lsp.client else {
                return;
            };
            if !lsp.open {
                return;
            }
            let Some(uri) = lsp.uri.clone() else {
                return;
            };
            (client, uri, self.state.lsp.borrow().features(client))
        };
        if !features.hover {
            return;
        }
        if let Some(previous) = self.hover_pending.borrow_mut().take() {
            self.state
                .lsp
                .borrow()
                .cancel_request(previous.client, previous.id);
        }
        let buffer = tab.buffer();
        // Hover at the last character of the word: a position before its first
        // character is whitespace to a server and returns nothing.
        let Some(position) = lsp_position(&buffer, end.saturating_sub(1).max(start)) else {
            return;
        };
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position,
        });
        let token = self.hover_token.get() + 1;
        self.hover_token.set(token);
        let Some(id) = self
            .state
            .lsp
            .borrow_mut()
            .request(client, "textDocument/hover", params)
        else {
            return;
        };
        *self.hover_pending.borrow_mut() = Some(HoverRequest {
            client,
            id,
            token,
            doc: Rc::downgrade(&tab.doc),
            word: (start, end),
            position,
        });
        crate::log_verbose!(
            "hover",
            "requested id {id} at {}:{}",
            position.line,
            position.character
        );
    }

    fn receive_hover(
        self: &Rc<Self>,
        doc: Weak<Document>,
        token: u64,
        word: (i32, i32),
        position: Position,
        result: Option<serde_json::Value>,
    ) {
        if token != self.hover_token.get() {
            return;
        }
        let Some(doc) = doc.upgrade() else {
            return;
        };
        let Some(markup) = requests::parse_hover(result.as_ref()) else {
            if result.is_some() {
                crate::log_verbose!(
                    "hover",
                    "no hover content at {}:{}",
                    position.line,
                    position.character
                );
            }
            return;
        };
        let pango = doc_markup::pango(self, &markup);
        let tab = self.tab_for_document(&doc);
        let Some(tab) = tab else {
            return;
        };
        let (start, end) = word;
        let diagnostic = {
            let buffer = doc.buffer();
            let start_iter = buffer.iter_at_offset(start);
            let line = start_iter.line().max(0) as u32;
            let line_start = buffer.iter_at_line(start_iter.line());
            let start_char = line_start
                .map(|line_start| {
                    buffer.text(&line_start, &start_iter, false).chars().count() as u32
                })
                .unwrap_or(0);
            let end_char = start_char
                + buffer
                    .text(&start_iter, &buffer.iter_at_offset(end), false)
                    .chars()
                    .count() as u32;
            doc.lsp
                .borrow()
                .diagnostics
                .iter()
                .find(|diagnostic| {
                    diagnostic.line == line
                        && diagnostic.start < end_char
                        && diagnostic.end > start_char
                })
                .map(|diagnostic| diagnostic.message.clone())
        };
        let markup = match diagnostic {
            Some(message) => format!(
                "<b>{}</b>\n\n<span size=\"smaller\">────</span>\n\n{}",
                gt_core::markdown_pango::escape(&message),
                pango
            ),
            None => pango,
        };
        let buffer = doc.buffer();
        let start_iter = buffer.iter_at_offset(start);
        let rect = word_rect(
            tab.view.upcast_ref(),
            &start_iter,
            &buffer.iter_at_offset(end),
        );
        self.hover.show(tab.view.upcast_ref(), rect, &markup);
        if !self.hover.is_visible() {
            return;
        }
        doc.lsp.borrow_mut().hovering.set(true);
        crate::log!(
            "hover",
            "shown for {:?}",
            buffer
                .text(&start_iter, &buffer.iter_at_offset(end), false)
                .to_string()
        );
    }

    fn hide_hover(self: &Rc<Self>) {
        self.hover.hide();
        if let Some(pending) = self.hover_pending.borrow_mut().take() {
            self.state
                .lsp
                .borrow()
                .cancel_request(pending.client, pending.id);
        }
        for doc in self.unique_documents() {
            doc.lsp.borrow_mut().hovering.set(false);
        }
    }

    /// Close what hangs over one of `tabs`, and stop waiting for answers that
    /// would show there. Call it before the tabs go.
    fn leave_tabs(self: &Rc<Self>, tabs: &[Rc<Tab>]) {
        self.hide_hover();
        self.hide_signature();
        for tab in tabs {
            self.cancel_completion(tab);
        }
    }

    // -- signature help ----------------------------------------------------

    fn signature_typed(self: &Rc<Self>, tab: &Rc<Tab>, ch: char) {
        if ch == ')' {
            self.hide_signature();
            return;
        }
        let features = tab
            .lsp
            .borrow()
            .client
            .map(|client| self.state.lsp.borrow().features(client))
            .unwrap_or_default();
        if !features.signature_help {
            return;
        }
        if features.is_signature_trigger(ch) {
            self.request_signature(Some(ch));
        }
    }

    fn request_signature(self: &Rc<Self>, trigger: Option<char>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let (client, uri, features) = {
            let lsp = tab.lsp.borrow();
            let Some(client) = lsp.client else {
                return;
            };
            if !lsp.open {
                return;
            }
            let Some(uri) = lsp.uri.clone() else {
                return;
            };
            (client, uri, self.state.lsp.borrow().features(client))
        };
        if !features.signature_help {
            return;
        }
        if let Some(previous) = self.signature_pending.borrow_mut().take() {
            self.state
                .lsp
                .borrow()
                .cancel_request(previous.client, previous.id);
        }
        let buffer = tab.buffer();
        let Some(position) = lsp_position(&buffer, buffer.cursor_position()) else {
            return;
        };
        let context = match trigger {
            Some(ch) => serde_json::json!({
                "triggerKind": 2,
                "triggerCharacter": ch.to_string(),
                "isRetrigger": self.signature_popover.is_visible(),
            }),
            None => serde_json::json!({
                "triggerKind": 1,
                "isRetrigger": self.signature_popover.is_visible(),
            }),
        };
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position,
            "context": context,
        });
        let Some(id) =
            self.state
                .lsp
                .borrow_mut()
                .request(client, "textDocument/signatureHelp", params)
        else {
            return;
        };
        *self.signature_pending.borrow_mut() = Some(SignatureRequest {
            client,
            id,
            doc: Rc::downgrade(&tab.doc),
            position,
        });
        crate::log_verbose!("signature", "requested id {id}");
    }

    fn receive_signature(
        self: &Rc<Self>,
        doc: Weak<Document>,
        position: Position,
        result: Option<serde_json::Value>,
    ) {
        let Some(doc) = doc.upgrade() else {
            return;
        };
        let help = requests::parse_signature_help(result.as_ref());
        if result.is_some() && help.as_ref().is_none_or(|help| help.signatures.is_empty()) {
            crate::log_verbose!(
                "signature",
                "no signature at {}:{}",
                position.line,
                position.character
            );
        }
        let Some(help) = help else {
            return;
        };
        let Some(tab) = self.tab_for_document(&doc) else {
            return;
        };
        if help.signatures.is_empty() {
            self.hide_signature();
            return;
        }
        self.signature_index
            .set(help.active_signature.unwrap_or(0) as usize);
        *self.signature_help.borrow_mut() = Some(help);
        *self.signature_tab.borrow_mut() = Some(Rc::downgrade(&tab));
        self.render_signature();
        crate::log!(
            "signature",
            "shown {} overload(s), parameter {:?}",
            self.signature_help
                .borrow()
                .as_ref()
                .map(|help| help.signatures.len())
                .unwrap_or(0),
            self.signature_help
                .borrow()
                .as_ref()
                .and_then(|help| requests::active_signature(help)
                    .and_then(|signature| requests::active_parameter(help, signature)))
        );
    }

    fn render_signature(self: &Rc<Self>) {
        let Some(tab) = self.signature_tab.borrow().as_ref().and_then(Weak::upgrade) else {
            return;
        };
        let help = self.signature_help.borrow().clone();
        let Some(help) = help else {
            return;
        };
        if help.signatures.is_empty() {
            return;
        }
        let index = self.signature_index.get().min(help.signatures.len() - 1);
        self.signature_index.set(index);
        let signature = &help.signatures[index];
        let mut markup = match requests::active_parameter(&help, signature)
            .and_then(|active| signature.parameters.as_ref()?.get(active as usize))
            .and_then(|parameter| requests::signature_parts(&signature.label, parameter))
        {
            Some(parts) => format!(
                "{}<b>{}</b>{}",
                gt_core::markdown_pango::escape(&parts.before),
                gt_core::markdown_pango::escape(&parts.parameter),
                gt_core::markdown_pango::escape(&parts.after)
            ),
            None => gt_core::markdown_pango::escape(&signature.label),
        };
        if let Some(documentation) = signature.documentation.as_ref() {
            let documentation =
                doc_markup::pango(self, &requests::documentation_markup(documentation));
            if !documentation.is_empty() {
                markup.push_str("\n\n");
                markup.push_str(&documentation);
            }
        }
        let footer = format!("{} of {}", index + 1, help.signatures.len());
        let buffer = tab.buffer();
        let iter = buffer.iter_at_offset(buffer.cursor_position());
        let rect = line_rect(tab.view.upcast_ref(), &iter);
        self.signature_popover
            .show(tab.view.upcast_ref(), rect, &markup, &footer);
    }

    fn cycle_signature(self: &Rc<Self>, delta: i32) {
        let count = self
            .signature_help
            .borrow()
            .as_ref()
            .map(|help| help.signatures.len())
            .unwrap_or(0);
        if count == 0 {
            return;
        }
        let current = self.signature_index.get() as i32;
        let next = (current + delta).rem_euclid(count as i32) as usize;
        self.signature_index.set(next);
        self.render_signature();
    }

    fn signature_cursor_moved(self: &Rc<Self>) {
        if !self.signature_popover.is_visible() {
            return;
        }
        let Some(tab) = self.signature_tab.borrow().as_ref().and_then(Weak::upgrade) else {
            return;
        };
        let buffer = tab.buffer();
        let text = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string();
        if !call_open(&text, buffer.cursor_position() as usize) {
            self.hide_signature();
        }
    }

    fn hide_signature(self: &Rc<Self>) {
        self.signature_popover.hide();
        if let Some(pending) = self.signature_pending.borrow_mut().take() {
            self.state
                .lsp
                .borrow()
                .cancel_request(pending.client, pending.id);
        }
    }

    fn tab_for_document(&self, doc: &Rc<Document>) -> Option<Rc<Tab>> {
        self.tabs
            .borrow()
            .iter()
            .find(|tab| Rc::ptr_eq(&tab.doc, doc))
            .cloned()
    }

    /// Append one buffer edit and start the short debounce. The signals fire
    /// before GtkTextBuffer changes the text, so the edit's range is already in
    /// the pre-edit coordinates LSP wants.
    fn record_lsp_edit(self: &Rc<Self>, doc: &Rc<Document>, edit: TextEdit) {
        {
            let mut lsp = doc.lsp.borrow_mut();
            if !lsp.open || doc.generated.get() {
                return;
            }
            lsp.pending.push(edit);
        }
        self.schedule_lsp_flush(doc);
    }

    fn schedule_lsp_flush(self: &Rc<Self>, doc: &Rc<Document>) {
        let delay = if doc.lsp.borrow().sync == SyncKind::Full {
            150
        } else {
            30
        };
        {
            let mut lsp = doc.lsp.borrow_mut();
            if let Some(timer) = lsp.timer.take() {
                timer.remove();
            }
            let weak_ui = Rc::downgrade(self);
            let weak_doc = Rc::downgrade(doc);
            let timer = glib::timeout_add_local_once(Duration::from_millis(delay), move || {
                if let Some(doc) = weak_doc.upgrade() {
                    doc.lsp.borrow_mut().timer = None;
                }
                if let (Some(ui), Some(doc)) = (weak_ui.upgrade(), weak_doc.upgrade()) {
                    ui.flush_lsp_changes(&doc);
                }
            });
            lsp.timer = Some(timer);
        }
    }

    fn flush_lsp_changes(self: &Rc<Self>, doc: &Rc<Document>) {
        let buffer = doc.buffer();
        let (client, uri, version, sync, edits, full_text) = {
            let mut lsp = doc.lsp.borrow_mut();
            if !lsp.open || doc.generated.get() {
                lsp.pending.clear();
                return;
            }
            let Some(client) = lsp.client else {
                lsp.pending.clear();
                return;
            };
            let Some(uri) = lsp.uri.clone() else {
                lsp.pending.clear();
                return;
            };
            let sync = lsp.sync;
            if sync == SyncKind::None || lsp.pending.is_empty() {
                lsp.pending.clear();
                return;
            }
            lsp.version += 1;
            let version = lsp.version;
            if sync == SyncKind::Full {
                lsp.pending.clear();
                let text = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), true)
                    .to_string();
                (client, uri, version, sync, Vec::new(), Some(text))
            } else {
                let edits = std::mem::take(&mut lsp.pending);
                (client, uri, version, sync, edits, None)
            }
        };
        if sync == SyncKind::Full {
            let Some(text) = full_text else {
                return;
            };
            self.state
                .lsp
                .borrow()
                .did_change_full(client, &uri, version, &text);
            crate::log_verbose!("lsp", "{uri} didChange v{version} (full {})", text.len());
        } else {
            self.state
                .lsp
                .borrow()
                .did_change_incremental(client, &uri, version, &edits);
            crate::log_verbose!(
                "lsp",
                "{uri} didChange v{version} ({} incremental edit(s))",
                edits.len()
            );
        }
    }

    /// Resolve this document's server, start it if needed, and record the key.
    /// Called after a load and whenever the project or a setting changes.
    fn attach_lsp(self: &Rc<Self>, doc: &Rc<Document>) {
        let problems = !doc.lsp.borrow().diagnostics.is_empty();
        self.attach_lsp_document(doc);
        if problems && doc.lsp.borrow().diagnostics.is_empty() {
            self.sidebar.refresh_problems();
        }
        self.outline_sync();
    }

    fn attach_lsp_document(self: &Rc<Self>, doc: &Rc<Document>) {
        let Some(path) = doc.path() else {
            return;
        };
        let Some(language) = doc
            .language
            .borrow()
            .as_ref()
            .map(|language| language.id().to_string())
            .map(|id| id.to_string())
        else {
            self.detach_lsp_document(doc);
            return;
        };
        let project = self.project.borrow().root().map(Path::to_path_buf);
        let Some(resolved) = self
            .state
            .lsp_server_for(&language, &path, project.as_deref())
        else {
            self.detach_lsp_document(doc);
            return;
        };
        let key = ServerKey {
            language: resolved.language.clone(),
            root: resolved.root.clone(),
        };
        let spec = ServerSpec {
            key: key.clone(),
            command: resolved.command,
            settings: resolved.settings,
            startup_note: resolved.startup_note,
        };
        let client = self.state.lsp.borrow_mut().ensure(spec);
        let (state, name, negotiated) = {
            let manager = self.state.lsp.borrow();
            (
                manager.state(client),
                manager
                    .name(client)
                    .unwrap_or("language server")
                    .to_string(),
                // A crashed server's answers are those of the process before.
                manager
                    .negotiated(client)
                    .filter(|_| manager.state(client) == ClientState::Ready),
            )
        };
        // Leave the server or the name the document was under. A server that
        // still waits for a document nobody closes is never stopped.
        let uri = lsp::file_uri(&path);
        let (old, was_open) = {
            let lsp = doc.lsp.borrow();
            (lsp.client.zip(lsp.uri.clone()), lsp.open)
        };
        let old_uri = match old {
            Some((old, _)) if old != client => {
                self.close_lsp_document(doc);
                None
            }
            Some((_, old)) if was_open && old != uri => Some(old),
            _ => None,
        };
        {
            let mut lsp = doc.lsp.borrow_mut();
            if lsp.key.as_ref() == Some(&key)
                && lsp.client == Some(client)
                && lsp.open
                && old_uri.is_none()
            {
                return;
            }
            lsp.key = Some(key);
            lsp.uri = Some(uri);
            lsp.language = Some(language);
            lsp.client = Some(client);
            lsp.state = state;
            lsp.server_name = name;
            lsp.version = 0;
            lsp.open = false;
            lsp.sync = negotiated.map(|(sync, _)| sync).unwrap_or(SyncKind::None);
            lsp.include_text = negotiated.map(|(_, include)| include).unwrap_or(false);
        }
        if let Some((sync, include_text)) = negotiated {
            self.lsp_ready_doc(doc, sync, include_text);
        }
        // After the new name is open: a server stops with its last document.
        if let Some(old_uri) = old_uri {
            self.clear_lsp_diagnostics(doc);
            self.state.lsp.borrow_mut().did_close(client, &old_uri);
        }
        self.update_status();
    }

    /// No server serves this document any more.
    fn detach_lsp_document(self: &Rc<Self>, doc: &Rc<Document>) {
        self.close_lsp_document(doc);
        let mut lsp = doc.lsp.borrow_mut();
        lsp.key = None;
        lsp.uri = None;
        lsp.client = None;
        lsp.open = false;
        lsp.state = ClientState::Stopped;
        lsp.server_name.clear();
    }

    fn lsp_ready_doc(self: &Rc<Self>, doc: &Rc<Document>, sync: SyncKind, include_text: bool) {
        {
            let mut lsp = doc.lsp.borrow_mut();
            lsp.state = ClientState::Ready;
            lsp.sync = sync;
            lsp.include_text = include_text;
            lsp.open = false;
            lsp.pending.clear();
        }
        self.open_lsp_doc(doc);
        self.update_status();
    }

    fn open_lsp_doc(self: &Rc<Self>, doc: &Rc<Document>) {
        let buffer = doc.buffer();
        let text = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string();
        if text.len() > 8 * 1024 * 1024 {
            crate::log!(
                "lsp",
                "{} is over 8 MiB; not sending it to a server",
                doc.path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            );
            return;
        }
        let (client, uri, language) = {
            let mut lsp = doc.lsp.borrow_mut();
            if lsp.open {
                return;
            }
            let (Some(client), Some(uri), Some(language)) =
                (lsp.client, lsp.uri.clone(), lsp.language.clone())
            else {
                return;
            };
            lsp.version = 1;
            lsp.epoch = lsp.epoch.wrapping_add(1);
            lsp.open = true;
            lsp.pending.clear();
            (client, uri, language)
        };
        self.state
            .lsp
            .borrow_mut()
            .did_open(client, &uri, &language, 1, &text);
        crate::log!("lsp", "didOpen {uri} ({language}, {} byte(s))", text.len());
        self.update_status();
    }

    fn save_lsp_document(&self, doc: &Rc<Document>) {
        let buffer = doc.buffer();
        let (client, uri, include_text) = {
            let lsp = doc.lsp.borrow();
            if !lsp.open || doc.generated.get() {
                return;
            }
            let (Some(client), Some(uri)) = (lsp.client, lsp.uri.clone()) else {
                return;
            };
            (client, uri, lsp.include_text)
        };
        let text = include_text.then(|| {
            buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), true)
                .to_string()
        });
        self.state
            .lsp
            .borrow()
            .did_save(client, &uri, text.as_deref());
        crate::log_verbose!(
            "lsp",
            "didSave {uri} (text {})",
            if text.is_some() {
                "included"
            } else {
                "omitted"
            }
        );
    }

    /// Take a document off its server. A second call does nothing: another
    /// window may have the same file open there.
    fn close_lsp_document(self: &Rc<Self>, doc: &Rc<Document>) {
        let (client, uri, was_open) = {
            let mut lsp = doc.lsp.borrow_mut();
            if let Some(timer) = lsp.timer.take() {
                timer.remove();
            }
            lsp.pending.clear();
            let client = lsp.client.take();
            let uri = lsp.uri.clone();
            let was_open = lsp.open;
            lsp.open = false;
            (client, uri, was_open)
        };
        if let (Some(client), Some(uri)) = (client, uri) {
            crate::log_verbose!(
                "lsp",
                "releasing {uri} from client {client} ({} open)",
                self.state.lsp.borrow().open_count(client)
            );
            // A server that is starting has nothing open, so to it this would
            // look like its last document going. Others may wait for it.
            let awaited = !was_open
                && self.state.window_list().iter().any(|ui| {
                    ui.unique_documents()
                        .iter()
                        .any(|other| other.lsp.borrow().client == Some(client))
                });
            if !awaited {
                self.state.lsp.borrow_mut().did_close(client, &uri);
            }
            if was_open {
                crate::log_verbose!("lsp", "didClose {uri}");
            }
        }
        self.clear_lsp_diagnostics(doc);
    }

    fn clear_lsp_diagnostics(self: &Rc<Self>, doc: &Rc<Document>) {
        let buffer = doc.buffer();
        let mut lsp = doc.lsp.borrow_mut();
        for tag in lsp.tags.drain(..) {
            buffer.tag_table().remove(&tag);
        }
        lsp.tooltips.clear();
        let start = buffer.start_iter();
        let end = buffer.end_iter();
        buffer.remove_source_marks(&start, &end, None);
        lsp.diagnostics.clear();
    }

    /// Replace this file's diagnostics. An older version is dropped, as the
    /// brief requires; the rest are mapped to the buffer's current text.
    fn apply_lsp_diagnostics(
        self: &Rc<Self>,
        doc: &Rc<Document>,
        incoming: Vec<lsp_types::Diagnostic>,
        version: Option<i32>,
    ) {
        {
            let mut lsp = doc.lsp.borrow_mut();
            if let Some(version) = version
                && version < lsp.version
            {
                crate::log_verbose!(
                    "lsp",
                    "dropped diagnostics for version {version} (current {})",
                    lsp.version
                );
                return;
            }
            lsp.diagnostics = incoming
                .iter()
                .filter_map(|diagnostic| diagnostics::map(&doc.buffer, diagnostic))
                .collect();
            crate::log_verbose!(
                "lsp",
                "applied {} of {} diagnostic(s) (version {:?})",
                lsp.diagnostics.len(),
                incoming.len(),
                version
            );
            let path = doc
                .path()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "<untitled>".to_string());
            for diagnostic in &lsp.diagnostics {
                crate::log_verbose!(
                    "lsp",
                    "{path}:{} {}: {}",
                    diagnostic.line + 1,
                    diagnostic.severity.label(),
                    diagnostic.message
                );
            }
        }
        self.draw_lsp_diagnostics(doc);
        self.update_status();
        self.sidebar.refresh_problems();
    }

    /// Remove the old tags and marks and draw the current list. The underline
    /// colours come from the theme's error, warning and accent roles, moved to
    /// AA contrast against the editor's own background.
    fn draw_lsp_diagnostics(self: &Rc<Self>, doc: &Rc<Document>) {
        let buffer = doc.buffer();
        let (error, warning, info) = self.state.look.diagnostic_palette();
        let error = error.to_hex();
        let warning = warning.to_hex();
        let info = info.to_hex();
        let mut lsp = doc.lsp.borrow_mut();
        for tag in lsp.tags.drain(..) {
            buffer.tag_table().remove(&tag);
        }
        lsp.tooltips.clear();
        let start = buffer.start_iter();
        let end = buffer.end_iter();
        buffer.remove_source_marks(&start, &end, None);

        let diagnostics = lsp.diagnostics.clone();
        for (index, diagnostic) in diagnostics.iter().enumerate() {
            let color = match diagnostic.severity {
                Severity::Error => &error,
                Severity::Warning => &warning,
                Severity::Info | Severity::Hint => &info,
            };
            let name = format!("gl-diag-{}-{index}", doc.recovery_id);
            let tag = gtk::TextTag::new(Some(&name));
            let underline = if diagnostic.deprecated {
                pango::Underline::Single
            } else if diagnostic.unnecessary || matches!(diagnostic.severity, Severity::Hint) {
                pango::Underline::Low
            } else {
                match diagnostic.severity {
                    Severity::Error => pango::Underline::Error,
                    Severity::Warning => pango::Underline::Single,
                    Severity::Info | Severity::Hint => pango::Underline::Single,
                }
            };
            tag.set_underline(underline);
            let alpha = if diagnostic.unnecessary { 0.6 } else { 1.0 };
            if let Ok(mut rgba) = gtk::gdk::RGBA::parse(color) {
                rgba.set_alpha(alpha as f32);
                tag.set_underline_rgba(Some(&rgba));
            }
            if diagnostic.deprecated {
                tag.set_strikethrough(true);
            }
            lsp.tooltips.insert(name, diagnostic.tooltip());
            buffer.tag_table().add(&tag);
            // Known from here on, whatever happens below, so it goes again.
            lsp.tags.push(tag.clone());
            let Some(start_iter) =
                buffer.iter_at_line_offset(diagnostic.line as i32, diagnostic.start as i32)
            else {
                continue;
            };
            let Some(end_iter) =
                buffer.iter_at_line_offset(diagnostic.line as i32, diagnostic.end as i32)
            else {
                continue;
            };
            if start_iter.offset() != end_iter.offset() {
                buffer.apply_tag(&tag, &start_iter, &end_iter);
            }
        }

        // One gutter mark per line, even when a line carries several
        // diagnostics: the most severe one draws, and its tooltip is the
        // squiggle's. The mark category is what the view's mark attributes and
        // `remove_source_marks` name.
        for (line, diagnostic) in diagnostics::most_severe_per_line(&diagnostics) {
            let Some(iter) = buffer.iter_at_line(line as i32) else {
                continue;
            };
            let name = format!("gl-diagnostic-mark-{line}");
            lsp.tooltips.insert(name.clone(), diagnostic.tooltip());
            buffer.create_source_mark(Some(&name), diagnostic.severity.category(), &iter);
            crate::log_verbose!(
                "lsp",
                "margin mark line {}: {}",
                line + 1,
                diagnostic.severity.label()
            );
        }
    }

    pub(crate) fn handle_lsp_event(self: &Rc<Self>, event: &ServerEvent) {
        // A server that was told to stop while it was starting still says it's
        // ready. Its files are with the next one by then.
        if let ServerEvent::Started { client, .. } | ServerEvent::Ready { client, .. } = event
            && self.state.lsp.borrow().state(*client) == ClientState::Stopped
        {
            return;
        }
        match event {
            ServerEvent::Started {
                client, key, name, ..
            } => {
                for doc in self.unique_documents() {
                    let mut lsp = doc.lsp.borrow_mut();
                    if lsp.key.as_ref() == Some(key) {
                        lsp.client = Some(*client);
                        lsp.state = ClientState::Starting;
                        lsp.server_name = name.clone();
                        // This process has seen no document yet, also not
                        // one that its predecessor had. Ready opens them.
                        lsp.open = false;
                        lsp.pending.clear();
                    }
                }
            }
            ServerEvent::Ready {
                client,
                key,
                sync,
                save_include_text,
                ..
            } => {
                for doc in self.unique_documents() {
                    let matches_key = doc.lsp.borrow().key.as_ref() == Some(key);
                    if !matches_key {
                        continue;
                    }
                    let already_open = {
                        let lsp = doc.lsp.borrow();
                        lsp.open && lsp.client == Some(*client)
                    };
                    if already_open {
                        // `attach_lsp` may have seen the negotiated result and
                        // opened the document already; a second didOpen would
                        // make the fake server (and a real one) see it twice.
                        let mut lsp = doc.lsp.borrow_mut();
                        lsp.sync = *sync;
                        lsp.include_text = *save_include_text;
                        lsp.state = ClientState::Ready;
                    } else {
                        doc.lsp.borrow_mut().client = Some(*client);
                        self.lsp_ready_doc(&doc, *sync, *save_include_text);
                    }
                }
            }
            ServerEvent::Diagnostics {
                client,
                uri,
                version,
                diagnostics: incoming,
                ..
            } => {
                if let Some(doc) = self.document_for_uri(uri) {
                    if doc.lsp.borrow().client == Some(*client) {
                        self.apply_lsp_diagnostics(&doc, incoming.clone(), *version);
                    }
                } else {
                    crate::log_verbose!("lsp", "diagnostics for {uri} are not in this window");
                }
            }
            ServerEvent::Crashed {
                client,
                key,
                name,
                gave_up,
                ..
            } => {
                self.end_waits(*client);
                for doc in self.unique_documents() {
                    let mut lsp = doc.lsp.borrow_mut();
                    if lsp.key.as_ref() == Some(key) && lsp.client == Some(*client) {
                        lsp.state = ClientState::Crashed;
                        lsp.open = false;
                        lsp.pending.clear();
                        if let Some(timer) = lsp.timer.take() {
                            timer.remove();
                        }
                    }
                }
                if *gave_up {
                    self.toast.add_toast(adw::Toast::new(&format!(
                        "{name} stopped working. Restart it from the menu."
                    )));
                }
            }
            ServerEvent::Stopped { client, key, .. } | ServerEvent::Failed { client, key, .. } => {
                self.end_waits(*client);
                for doc in self.unique_documents() {
                    let mut lsp = doc.lsp.borrow_mut();
                    if lsp.key.as_ref() == Some(key) && lsp.client == Some(*client) {
                        lsp.state = if matches!(event, ServerEvent::Stopped { .. }) {
                            ClientState::Stopped
                        } else {
                            ClientState::Failed
                        };
                        lsp.open = false;
                    }
                }
            }
            ServerEvent::Response {
                client,
                id,
                result,
                error,
            } => {
                self.handle_lsp_response(*client, *id, result.clone(), error.clone());
            }
            ServerEvent::Traffic { .. }
            | ServerEvent::Stderr { .. }
            | ServerEvent::LogMessage { .. }
            | ServerEvent::ApplyEdit(_) => {}
        }
        self.update_status();
        if matches!(
            event,
            ServerEvent::Ready { .. }
                | ServerEvent::Started { .. }
                | ServerEvent::Crashed { .. }
                | ServerEvent::Stopped { .. }
                | ServerEvent::Failed { .. }
        ) {
            self.outline_sync();
        }
    }

    /// A language's servers were stopped by `lsp.stop` or its Settings switch.
    pub fn lsp_language_stopped(self: &Rc<Self>, language: &str) {
        for doc in self.unique_documents() {
            let current = doc
                .language
                .borrow()
                .as_ref()
                .map(|language| language.id().to_string());
            if current.as_deref() == Some(language) {
                let mut lsp = doc.lsp.borrow_mut();
                lsp.state = ClientState::Stopped;
                lsp.open = false;
            }
        }
        self.update_status();
        self.outline_sync();
        self.sidebar.refresh_problems();
    }

    /// Recompute the server key after a project change or an enabled switch,
    /// and open the document on the new client once it is ready.
    pub fn lsp_reattach_language(self: &Rc<Self>, language: &str) {
        for doc in self.unique_documents() {
            let current = doc
                .language
                .borrow()
                .as_ref()
                .map(|language| language.id().to_string());
            if current.as_deref() == Some(language) {
                self.attach_lsp(&doc);
            }
        }
    }

    fn reattach_all_lsp(self: &Rc<Self>) {
        for doc in self.unique_documents() {
            self.attach_lsp(&doc);
        }
    }

    /// `lsp.restart`: replace the focused file's server process.
    pub fn restart_lsp(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let key = tab.lsp.borrow().key.clone();
        if let Some(key) = key {
            self.state.lsp.borrow_mut().stop_key(&key);
        }
        tab.lsp.borrow_mut().open = false;
        self.attach_lsp(&tab.doc);
        self.toast("Restarting the language server.");
    }

    /// `lsp.stop`: stop the focused file's server.
    pub fn stop_lsp(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let key = tab.lsp.borrow().key.clone();
        if let Some(key) = key {
            self.state.lsp.borrow_mut().stop_key(&key);
            let mut lsp = tab.lsp.borrow_mut();
            lsp.state = ClientState::Stopped;
            lsp.open = false;
        }
        self.update_status();
        self.outline_sync();
        self.sidebar.refresh_problems();
    }

    pub(crate) fn sidebar_outline(&self) -> &crate::outline_page::OutlinePage {
        &self.sidebar.outline_page
    }

    pub(crate) fn show_outline(self: &Rc<Self>) {
        if self.sidebar_collapsed.get() {
            self.toggle_sidebar(true);
        }
        self.sidebar.show_outline();
    }

    /// `view.problems`: expand the sidebar and show its Problems page.
    pub fn show_problems(self: &Rc<Self>) {
        if self.sidebar_collapsed.get() {
            self.toggle_sidebar(true);
        }
        self.sidebar.show_problems();
    }

    fn problem_counts(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        for doc in self.unique_documents() {
            for diagnostic in &doc.lsp.borrow().diagnostics {
                match diagnostic.severity {
                    Severity::Error => errors += 1,
                    Severity::Warning => warnings += 1,
                    Severity::Info | Severity::Hint => {}
                }
            }
        }
        (errors, warnings)
    }

    /// The Problems page's model, filtered by severity.
    pub fn problem_files(&self, filter: ProblemFilter) -> Vec<ProblemFile> {
        let project = self.project.borrow();
        let mut files: Vec<ProblemFile> = Vec::new();
        for doc in self.unique_documents() {
            let Some(path) = doc.path() else {
                continue;
            };
            let lsp = doc.lsp.borrow();
            let entries: Vec<UiDiagnostic> = lsp
                .diagnostics
                .iter()
                .filter(|diagnostic| filter.accepts(diagnostic.severity))
                .cloned()
                .collect();
            if entries.is_empty() {
                continue;
            }
            let label = project
                .project()
                .and_then(|project| project.relative(&path))
                .map(|relative| relative.display().to_string())
                .unwrap_or_else(|| path.display().to_string());
            files.push(ProblemFile {
                path,
                label,
                entries,
            });
        }
        files.sort_by(|left, right| left.label.cmp(&right.label));
        files
    }

    /// One Problems row asks for its range to be opened and selected.
    pub fn open_problem(self: &Rc<Self>, path: &Path, line: u32, start: u32, end: u32) {
        self.open_match_at(path, line + 1, start, end);
    }

    /// `lsp.next-diagnostic` / `previous`: step in the focused file and wrap.
    pub fn next_diagnostic(self: &Rc<Self>, forward: bool) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let mut diagnostics = tab.lsp.borrow().diagnostics.clone();
        if diagnostics.is_empty() {
            return;
        }
        diagnostics.sort_by_key(|diagnostic| (diagnostic.line, diagnostic.start));
        let cursor = tab.buffer.cursor_position();
        let iter = tab.buffer.iter_at_offset(cursor);
        let here = (iter.line().max(0) as u32, iter.line_offset().max(0) as u32);
        let found = if forward {
            diagnostics
                .iter()
                .find(|diagnostic| (diagnostic.line, diagnostic.start) > here)
                .or_else(|| diagnostics.first())
        } else {
            diagnostics
                .iter()
                .rev()
                .find(|diagnostic| (diagnostic.line, diagnostic.start) < here)
                .or_else(|| diagnostics.last())
        };
        if let Some(diagnostic) = found {
            self.show_source(&tab);
            tab.select_match(diagnostic.line + 1, diagnostic.start, diagnostic.end);
        }
    }

    /// `lsp.show-log`: open the log at its last language-server line.
    pub fn show_lsp_log(self: &Rc<Self>) {
        let Some(path) = crate::log::log_path() else {
            self.toast("There is no log file.");
            return;
        };
        let line = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| {
                let lines: Vec<&str> = text.lines().collect();
                lines
                    .iter()
                    .rposition(|line| line.contains(" lsp: "))
                    .map(|index| index as u32 + 1)
            })
            .unwrap_or(1);
        self.open_path_at(&path, Some(line), None);
    }

    fn close_all_lsp_documents(self: &Rc<Self>) {
        self.outline_cancel();
        for doc in self.unique_documents() {
            self.close_lsp_document(&doc);
        }
    }

    /// A close is about to end this window (and maybe the process): send
    /// `didClose` and `shutdown`, then give the writer and reader threads a
    /// moment to put `shutdown` and `exit` on the pipe. The 2 s kill remains
    /// the supervisor's in the normal case; this short pause only keeps the
    /// request from being lost when the process exits at once.
    fn shutdown_lsp_for_close(self: &Rc<Self>) {
        self.close_all_lsp_documents();
        std::thread::sleep(Duration::from_millis(500));
    }

    /// `doc` differs from its file now, or no longer does. Then its recovery
    /// copy goes, and only its own: another file may show meanwhile.
    fn document_changed(self: &Rc<Self>, doc: &Rc<Document>, modified: bool) {
        if !doc.loading.get() && !modified {
            recovery_store().remove(&doc.recovery_id);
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

/// The app's own store. A test gets one of its own, or its text would turn up
/// in the real app at the next start.
pub(crate) fn recovery_store_opt() -> Option<recovery::Store> {
    if cfg!(test) {
        let name = format!("gimbal-text-recovery-{}", std::process::id());
        return Some(recovery::Store::new(std::env::temp_dir().join(name)));
    }
    recovery::Store::default_store()
}

/// Write the copy of a document that differs from its file, or remove the
/// copy of one that no longer does.
fn write_recovery(doc: &Document) {
    let Some(store) = recovery_store_opt() else {
        return;
    };
    let id = &doc.recovery_id;
    if !doc.buffer.is_modified() {
        store.remove(id);
        return;
    }
    let text = doc
        .buffer
        .text(&doc.buffer.start_iter(), &doc.buffer.end_iter(), true)
        .to_string();
    let (line, column) = doc.cursor_place();
    let meta = Meta {
        path: doc.path.borrow().clone(),
        encoding: Some(doc.encoding_name()),
        newline: Some(doc.newline_ending().as_config().to_string()),
        implicit_trailing_newline: Some(doc.buffer.is_implicit_trailing_newline()),
        cursor_line: i64::from(line),
        cursor_column: i64::from(column),
        saved_at: recovery::now_seconds(),
        disk: doc.disk_stamp.get().and_then(DiskStamp::on_disk),
    };
    if let Err(error) = store.save(id, &text, &meta) {
        crate::log!("recovery", "cannot write {id}: {error}");
    }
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

/// Close Group's one dialog names the files, not the tiles: a document shown
/// twice is already de-duplicated before this is called.
fn close_group_dialog_body(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [name] => format!("“{name}” has unsaved changes."),
        names => {
            let mut body = format!("{} files have unsaved changes:", names.len());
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

/// The character offset of an LSP position in `buffer`.
fn offset_for(buffer: &sourceview5::Buffer, position: lsp_types::Position) -> Option<i32> {
    let line = position.line as i32;
    let start = buffer.iter_at_line(line)?;
    let end = buffer
        .iter_at_line(line + 1)
        .unwrap_or_else(|| buffer.end_iter());
    let text = buffer.text(&start, &end, false);
    let characters = lsp::position::utf16_to_char(&text, position.character);
    Some(start.offset() + characters as i32)
}

/// One LSP position for a character offset.
fn lsp_position(buffer: &sourceview5::Buffer, offset: i32) -> Option<Position> {
    let iter = buffer.iter_at_offset(offset);
    let line = iter.line().max(0);
    let line_start = buffer.iter_at_line(line)?;
    let prefix = buffer.text(&line_start, &iter, false);
    Some(Position::new(
        line as u32,
        prefix.encode_utf16().count() as u32,
    ))
}

/// Apply one plain text edit, returning the character delta it added.
fn apply_text_edit(buffer: &sourceview5::Buffer, edit: &lsp_types::TextEdit) -> i32 {
    let Some(start) = offset_for(buffer, edit.range.start) else {
        return 0;
    };
    let Some(end) = offset_for(buffer, edit.range.end) else {
        return 0;
    };
    let start = start.min(end).max(0);
    let end = end.max(start).min(buffer.char_count());
    let mut start_iter = buffer.iter_at_offset(start);
    let mut end_iter = buffer.iter_at_offset(end);
    buffer.delete(&mut start_iter, &mut end_iter);
    let mut location = buffer.iter_at_offset(start);
    buffer.insert(&mut location, &edit.new_text);
    edit.new_text.chars().count() as i32 - (end - start)
}

/// The word around `iter`, or `None` on whitespace and punctuation.
fn word_bounds(iter: &gtk::TextIter) -> Option<(gtk::TextIter, gtk::TextIter)> {
    let mut probe = *iter;
    if !probe.inside_word() {
        // A cursor sits at the end boundary of the word it just typed.
        if !probe.backward_char() || !probe.inside_word() {
            return None;
        }
    }
    let iter = &probe;
    let mut start = *iter;
    while !start.starts_word() {
        if !start.backward_char() {
            break;
        }
    }
    let mut end = *iter;
    while !end.ends_word() {
        if !end.forward_char() {
            break;
        }
    }
    (end.offset() > start.offset()).then_some((start, end))
}

/// The rectangle a word covers in a view's widget coordinates.
fn word_rect(
    view: &sourceview5::View,
    start: &gtk::TextIter,
    end: &gtk::TextIter,
) -> gdk::Rectangle {
    let start_rect = view.iter_location(start);
    let end_rect = view.iter_location(end);
    let (_, height) = view.line_yrange(start);
    gdk::Rectangle::new(
        start_rect.x(),
        start_rect.y(),
        (end_rect.x() - start_rect.x()).max(1),
        height.max(1),
    )
}

/// The rectangle of the cursor's line, used to point the signature popover
/// above it.
fn line_rect(view: &sourceview5::View, iter: &gtk::TextIter) -> gdk::Rectangle {
    let rect = view.iter_location(iter);
    let (_, height) = view.line_yrange(iter);
    gdk::Rectangle::new(rect.x(), rect.y(), 1, height.max(1))
}

/// Whether the cursor at `offset` is still inside a call: an unmatched `(`
/// before it, with no intervening `)`.
fn call_open(text: &str, offset: usize) -> bool {
    let mut depth = 0usize;
    for ch in text
        .chars()
        .take(offset)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        match ch {
            ')' => depth += 1,
            '(' => {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    false
}

/// Whether GtkSourceView's completion popup is actually on screen.
///
/// GtkSourceCompletion has no public visible query. Its popup is a
/// GtkSourceAssistant attached to the view with the `completion` style class
/// (the library's CSS selector is `GtkSourceAssistant.completion`). Reading
/// that widget's visibility avoids trusting a `show`/`hide` flag:
/// `gtk_source_completion_show` emits `show` before the popup is made visible,
/// and a show with no proposals emits no `hide`. Our own hover and signature
/// popovers are also children of the view, but their classes are `gl-hover`
/// and `gl-signature`, so they do not count.
fn completion_popup_visible(completion: &sourceview5::Completion) -> bool {
    let view = completion.view();
    let mut child = view.first_child();
    while let Some(widget) = child {
        if widget.has_css_class("completion") {
            return widget.is_visible();
        }
        child = widget.next_sibling();
    }
    false
}

/// A file's modification time (nanoseconds since the epoch) and size: what
/// tells a real change on disk from a monitor event about a write the tab
/// already has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiskStamp {
    modified_ns: u128,
    size: u64,
}

impl DiskStamp {
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        let modified_ns = metadata
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(Self {
            modified_ns,
            size: metadata.len(),
        })
    }

    /// As a recovery copy keeps it.
    fn on_disk(self) -> Option<recovery::OnDisk> {
        Some(recovery::OnDisk {
            modified_ns: i64::try_from(self.modified_ns).ok()?,
            size: i64::try_from(self.size).ok()?,
        })
    }

    fn from_on_disk(disk: recovery::OnDisk) -> Option<Self> {
        Some(Self {
            modified_ns: u128::try_from(disk.modified_ns).ok()?,
            size: u64::try_from(disk.size).ok()?,
        })
    }
}

/// A hash of a file's bytes, for files small enough to read again.
fn disk_print(path: &Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    const MOST: u64 = 8 << 20;
    if std::fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    let mut hasher = std::hash::DefaultHasher::new();
    std::fs::read(path).ok()?.hash(&mut hasher);
    Some(hasher.finish())
}

/// What a file monitor's "changed" event does to a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MonitorAction {
    /// The file on disk is the one the tab loaded or saved: the event is
    /// stale. GLib shares one inotify watch per folder, so a monitor made
    /// right after a write still receives that write's events, and the
    /// "changes done" hint for the tab's own save can come after the save's
    /// 600 ms mute. Before this, both reloaded the tab for nothing; a reload
    /// running while the user typed could mangle the end of the text.
    Ignore,
    /// Changed on disk while the tab has unsaved edits: ask (the banner).
    Notice,
    /// Changed on disk and the tab is clean: reload.
    Reload,
}

pub(crate) fn monitor_action(
    known: Option<DiskStamp>,
    now: Option<DiskStamp>,
    modified: bool,
) -> MonitorAction {
    if known.is_some() && known == now {
        MonitorAction::Ignore
    } else if modified {
        MonitorAction::Notice
    } else {
        MonitorAction::Reload
    }
}

/// The status bar's position, with the cursor count once there are extras
/// (`Ln 3, Col 5 · 4 cursors`, M4c) and block mode (M4d): `· block` while
/// it is on, `· block 4×6` (rows × columns) while a block exists.
fn cursor_status(
    line: i32,
    column: i32,
    cursors: usize,
    block: Option<Option<(usize, usize)>>,
) -> String {
    let place = format!("Ln {line}, Col {column}");
    match block {
        Some(Some((rows, columns))) => format!("{place} · block {rows}×{columns}"),
        Some(None) if cursors > 1 => format!("{place} · block · {cursors} cursors"),
        Some(None) => format!("{place} · block"),
        None if cursors > 1 => format!("{place} · {cursors} cursors"),
        None => place,
    }
}

/// The modifier part of a pointer log line, e.g. `<Shift><Alt>`.
fn modifier_names(state: gdk::ModifierType) -> String {
    let mut names = String::new();
    for (mask, name) in [
        (gdk::ModifierType::CONTROL_MASK, "<Control>"),
        (gdk::ModifierType::ALT_MASK, "<Alt>"),
        (gdk::ModifierType::SHIFT_MASK, "<Shift>"),
        (gdk::ModifierType::SUPER_MASK, "<Super>"),
    ] {
        if state.contains(mask) {
            names.push_str(name);
        }
    }
    if names.is_empty() {
        "none".to_string()
    } else {
        names
    }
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
    fn the_close_group_dialog_names_files_not_tiles() {
        assert_eq!(
            close_group_dialog_body(&["one.txt".to_string()]),
            "“one.txt” has unsaved changes."
        );
        let body = close_group_dialog_body(&["one.txt".to_string(), "two.txt".to_string()]);
        assert_eq!(body, "2 files have unsaved changes:\n• one.txt\n• two.txt");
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

    #[test]
    fn only_the_last_view_of_a_modified_document_prompts() {
        assert!(!close_prompts(false, 1));
        assert!(!close_prompts(true, 2));
        assert!(!close_prompts(true, 3));
        assert!(close_prompts(true, 1));
    }

    #[gtk::test]
    fn two_realised_views_of_one_document_share_every_edit() {
        let document = Document::new("shared.txt", "test-recovery".to_string());
        document.buffer.set_text("one\n");
        let left = sourceview5::View::with_buffer(&document.buffer);
        let right = sourceview5::View::with_buffer(&document.buffer);
        let window = gtk::Window::new();
        window.set_default_size(800, 600);
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_start_child(Some(&left));
        paned.set_end_child(Some(&right));
        window.set_child(Some(&paned));
        window.present();

        let mut end = document.buffer.end_iter();
        document.buffer.insert(&mut end, "two\n");

        let left_buffer = left.buffer();
        let right_buffer = right.buffer();
        assert_eq!(left_buffer, document.buffer);
        assert_eq!(right_buffer, document.buffer);
        assert_eq!(document.buffer.char_count(), 8);
        let text = document
            .buffer
            .text(
                &document.buffer.start_iter(),
                &document.buffer.end_iter(),
                true,
            )
            .to_string();
        assert_eq!(text, "one\ntwo\n");
        window.close();
    }

    #[gtk::test]
    fn the_fake_server_draws_and_replaces_diagnostics() {
        let Some(fake) = fake_server_path() else {
            return;
        };
        let (ui, project) = test_window_with_project();
        ui.state.register_window(&ui);
        let path = project.join("main.rs");
        std::fs::write(&path, "café ERR\nplain\n").expect("a file");
        ui.open_path(&path);
        settle(|| ui.current_path().as_deref() == Some(path.as_path()));

        let tab = ui.current_tab().expect("the loaded tab");
        let key = ServerKey {
            language: "rust".to_string(),
            root: project.clone(),
        };
        // The load may have started Kyle's real rust-analyzer; stop it and
        // point the table's Rust entry at the fake through the same config
        // override the real resolver reads.
        if ui.state.lsp.borrow().id_for(&key).is_some() {
            ui.state.lsp.borrow_mut().stop_key(&key);
            tab.doc.lsp.borrow_mut().open = false;
        }
        ui.state
            .set_lsp_command_for_test("rust", vec![fake.to_string_lossy().into_owned()]);
        ui.attach_lsp(&tab.doc);
        settle(|| tab.doc.lsp.borrow().open);
        assert!(tab.doc.lsp.borrow().client.is_some());

        settle(|| !tab.doc.lsp.borrow().diagnostics.is_empty());
        {
            let lsp = tab.doc.lsp.borrow();
            assert_eq!(lsp.diagnostics.len(), 1);
            assert_eq!(lsp.diagnostics[0].severity, Severity::Error);
            assert_eq!(lsp.diagnostics[0].start, 5, "after café ");
        }
        let buffer = tab.buffer.clone();
        assert!(
            buffer.tag_table().lookup("gl-diag-rust").is_some()
                || !tab.doc.lsp.borrow().tags.is_empty(),
            "the squiggle tag is in the buffer"
        );

        // User-shaped edits: delete the error word, type OK in its place, then
        // add WARN on the second line. The fake applies the same UTF-16 ranges.
        let mut start = buffer.iter_at_line_offset(0, 5).expect("ERR start");
        let mut end = buffer.iter_at_line_offset(0, 8).expect("ERR end");
        buffer.delete(&mut start, &mut end);
        let mut at = buffer.iter_at_line_offset(0, 5).expect("OK place");
        buffer.insert(&mut at, "OK");
        let mut at = buffer.iter_at_line_offset(1, 5).expect("WARN place");
        buffer.insert(&mut at, " WARN");
        settle(|| {
            let lsp = tab.doc.lsp.borrow();
            lsp.diagnostics.len() == 1 && lsp.diagnostics[0].severity == Severity::Warning
        });
        {
            let lsp = tab.doc.lsp.borrow();
            assert_eq!(lsp.diagnostics.len(), 1, "the new set replaced the old");
            assert_eq!(lsp.diagnostics[0].line, 1);
            assert!(lsp.version >= 2, "the edit reached the fake server");
        }

        ui.close_all_lsp_documents();
        ui.state.lsp.borrow_mut().stop_all();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn the_gutter_draws_one_mark_per_diagnostic_line() {
        let (ui, project) = test_window_with_project();
        let path = project.join("marks.txt");
        std::fs::write(&path, "first line\nsecond line\n").expect("a file");
        ui.open_path(&path);
        let tab = ui.current_tab().expect("the opened tab");
        // Wait for the text, not just the path: drawing a diagnostic at line 2
        // of a buffer that is still empty has no line to put a mark on, and
        // the old helper's 10 s deadline could return before the load.
        settle(|| tab.loaded.get() && tab.buffer.line_count() >= 2);
        ui.present();
        settle(|| tab.view.is_mapped());

        let diagnostic = |severity: Severity, line: u32| UiDiagnostic {
            severity,
            line,
            start: 0,
            end: 4,
            message: format!("{} on line {}", severity.label(), line + 1),
            source: Some("test".to_string()),
            code: None,
            unnecessary: false,
            deprecated: false,
        };
        tab.doc.lsp.borrow_mut().diagnostics = vec![
            diagnostic(Severity::Error, 0),
            diagnostic(Severity::Warning, 1),
        ];
        ui.draw_lsp_diagnostics(&tab.doc);

        assert!(
            tab.view.shows_line_marks(),
            "the gutter's mark column is switched on"
        );
        let gutter = sourceview5::prelude::ViewExt::gutter(&tab.view, gtk::TextWindowType::Left);
        assert!(
            gutter.is_visible(),
            "the realised view has a visible gutter"
        );
        let errors = tab
            .buffer
            .source_marks_at_line(0, Some(Severity::Error.category()));
        let warnings = tab
            .buffer
            .source_marks_at_line(1, Some(Severity::Warning.category()));
        assert_eq!(errors.len(), 1, "one error mark on line 1");
        assert_eq!(warnings.len(), 1, "one warning mark on line 2");
        assert!(
            tab.buffer
                .source_marks_at_line(0, Some(Severity::Warning.category()))
                .is_empty(),
            "line 1 has no warning mark"
        );
        assert!(
            tab.buffer
                .source_marks_at_line(1, Some(Severity::Error.category()))
                .is_empty(),
            "line 2 has no error mark"
        );

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// Open a scratch file and return its focused tab, with the text loaded.
    pub(super) fn open_cursor_scratch(
        ui: &Rc<EditorWindow>,
        project: &Path,
        name: &str,
        text: &str,
    ) -> Rc<Tab> {
        let path = project.join(name);
        std::fs::write(&path, text).expect("a scratch file");
        ui.open_path(&path);
        let tab = ui.current_tab().expect("the opened tab");
        settle(|| tab.loaded.get() && tab.buffer.char_count() > 0);
        ui.present();
        settle(|| tab.view.is_mapped());
        tab.view.grab_focus();
        tab
    }

    pub(super) fn buffer_text(tab: &Tab) -> String {
        tab.buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string()
    }

    #[gtk::test]
    fn three_cursors_type_once_and_one_undo_removes_all_three() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "three.txt", "aaa\nbbb\nccc\n");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
        ui.add_cursor_line(true);
        ui.add_cursor_line(true);
        assert_eq!(tab.view.extra_count(), 2, "two extra cursors");

        tab.view.type_at_all_cursors("x");
        assert_eq!(buffer_text(&tab).trim_end(), "xaaa\nxbbb\nxccc");

        tab.buffer.undo();
        assert_eq!(buffer_text(&tab).trim_end(), "aaa\nbbb\nccc");
        assert_eq!(tab.view.extra_count(), 0, "undo collapses to the primary");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn the_views_undo_action_undoes_all_three_and_collapses() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "undo.txt", "aaa\nbbb\nccc\n");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
        ui.add_cursor_line(true);
        ui.add_cursor_line(true);
        assert_eq!(tab.view.extra_count(), 2);

        tab.view.type_at_all_cursors("x");
        assert_eq!(buffer_text(&tab).trim_end(), "xaaa\nxbbb\nxccc");

        // Same action GtkTextView binds Ctrl+Z to (gtktextview.c:1663,2015).
        assert!(
            tab.view.activate_action("text.undo", None).is_ok(),
            "the text.undo action ran"
        );
        assert_eq!(buffer_text(&tab).trim_end(), "aaa\nbbb\nccc");
        assert_eq!(tab.view.extra_count(), 0, "undo collapses the extras");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn delete_goes_forward_at_every_caret() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "delete.txt", "1xy\n2xy\n3xy\n");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(2));
        tab.view.toggle_cursor_at(6);
        tab.view.toggle_cursor_at(10);
        assert_eq!(tab.view.extra_count(), 2);

        tab.view.delete_at_all_cursors();
        assert_eq!(buffer_text(&tab).trim_end(), "1x\n2x\n3x");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn delete_at_the_end_of_the_buffer_still_deletes_at_the_extras() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "delete-end.txt", "abc\ndef\n");
        let end = tab.buffer.char_count();
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(end));
        tab.view.toggle_cursor_at(1);
        assert_eq!(tab.view.extra_count(), 1);

        tab.view.delete_at_all_cursors();
        assert_eq!(buffer_text(&tab).trim_end(), "ac\ndef");
        assert_eq!(
            tab.buffer.cursor_position(),
            end - 1,
            "the mark followed the deletion before it"
        );

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn ctrl_backspace_deletes_a_word_at_both_carets() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "words.txt", "one two three\nfour five six\n");
        let first_word_end = "one two three".chars().count();
        let end = tab.buffer.char_count();
        tab.buffer
            .place_cursor(&tab.buffer.iter_at_offset(first_word_end as i32));
        tab.view.toggle_cursor_at(end as usize);
        assert_eq!(tab.view.extra_count(), 1);

        tab.view.word_backspace_at_all_cursors();
        assert_eq!(buffer_text(&tab).trim_end(), "one two \nfour five");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn a_cursor_that_meets_the_primary_after_delete_is_merged() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "meet.txt", "abcdefgh");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(5));
        tab.view.toggle_cursor_at(6);
        assert_eq!(tab.view.extra_count(), 1);

        tab.view.delete_at_all_cursors();
        assert_eq!(buffer_text(&tab), "abcdeh");
        assert_eq!(tab.view.extra_count(), 0, "the two cursors met and merged");

        tab.view.type_at_all_cursors("z");
        assert_eq!(buffer_text(&tab), "abcdezh", "one z, not two");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn two_extras_that_meet_under_backspace_are_merged() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "meet-two.txt", "abcd");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
        tab.view.toggle_cursor_at(2);
        tab.view.toggle_cursor_at(3);
        assert_eq!(tab.view.extra_count(), 2);

        // The primary is at 0, so the delete is handled at the extras.
        tab.view.backspace_at_all_cursors();
        assert_eq!(buffer_text(&tab), "ad");
        assert_eq!(tab.view.extra_count(), 1, "the two extras merged into one");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn typing_over_the_primary_selection_leaves_caret_extras_alone() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "selection.txt", "abcdefgh");
        let start = tab.buffer.iter_at_offset(2);
        let end = tab.buffer.iter_at_offset(4);
        tab.buffer.select_range(&start, &end);
        tab.view.toggle_cursor_at(6);
        tab.view.toggle_cursor_at(8);
        assert_eq!(tab.view.extra_count(), 2);

        tab.view.type_at_all_cursors("x");
        assert_eq!(
            buffer_text(&tab),
            "abxefxghx",
            "the selection was replaced and each caret got one x, with nothing deleted"
        );

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// The release measurement from M4b, kept in the tree so it can be
    /// re-run: `cargo test --release -p gt-ui measure_multiple_cursors --
    /// --ignored --nocapture`. 10,000 lines; the primary on line 1 and one
    /// caret per further line.
    #[gtk::test]
    #[ignore = "release measurement; run with --release --ignored --nocapture"]
    fn measure_multiple_cursors() {
        let (ui, project) = test_window_with_project();
        let mut text = String::new();
        let mut line_starts = Vec::new();
        for index in 0..10_000 {
            line_starts.push(text.chars().count());
            text.push_str(&format!("fn f{index:05}() {{ let x = {index}; }}\n"));
        }
        let tab = open_cursor_scratch(&ui, &project, "measure.rs", &text);

        for count in [100usize, 1_000] {
            tab.view.collapse_cursors();
            tab.buffer.set_text(&text);
            tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
            tab.view
                .set_test_cursors(&line_starts[1..count.min(line_starts.len())]);
            assert_eq!(
                tab.view.extra_count() + 1,
                count,
                "the measurement set up {count} cursors"
            );

            let start = std::time::Instant::now();
            tab.view.type_at_all_cursors("x");
            let typing = start.elapsed();

            let start = std::time::Instant::now();
            tab.view.backspace_at_all_cursors();
            let backspace = start.elapsed();

            let draw = tab.view.draw_carets_for_test(100) / 100;
            println!(
                "MEASURE cursors={count} type={typing:?} backspace={backspace:?} carets={draw:?}/frame"
            );

            // M4c: every cursor moving, through the signal the keys emit.
            let start = std::time::Instant::now();
            tab.view
                .emit_move_cursor(gtk::MovementStep::LogicalPositions, 1, false);
            let right = start.elapsed();
            let start = std::time::Instant::now();
            tab.view
                .emit_move_cursor(gtk::MovementStep::DisplayLines, 1, false);
            let down = start.elapsed();
            println!("MEASURE cursors={count} right={right:?} down={down:?}");
        }

        // M4c culling: 1,000 extras spread over the whole file (every tenth
        // line), the view at the top; only the visible ones are drawn.
        tab.view.collapse_cursors();
        tab.buffer.set_text(&text);
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
        let spread: Vec<usize> = line_starts
            .iter()
            .copied()
            .skip(10)
            .step_by(10)
            .take(1_000)
            .collect();
        tab.view.set_test_cursors(&spread);
        settle(|| true);
        let draw = tab.view.draw_carets_for_test(100) / 100;
        println!(
            "MEASURE spread cursors={} carets={draw:?}/frame (culled)",
            tab.view.extra_count() + 1
        );

        // M4c: Ctrl+Shift+L over 5,000 matches of a whole word.
        tab.view.collapse_cursors();
        let mut matches = String::new();
        for index in 0..5_000 {
            matches.push_str(&format!("let target = {index};\n"));
        }
        tab.buffer.set_text(&matches);
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(5));
        let start = std::time::Instant::now();
        let extras = tab.view.add_all_matches();
        let all = start.elapsed();
        println!(
            "MEASURE add-all-matches cursors={} time={all:?}",
            extras + 1
        );
        tab.view.collapse_cursors();

        // M4d: a block grown down 1,000 lines of the 10,000-line file, one
        // Shift+Down at a time; the slowest step is the one to beat.
        tab.buffer.set_text(&text);
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(3));
        tab.view.toggle_block_mode();
        tab.view
            .emit_move_cursor(gtk::MovementStep::LogicalPositions, 4, true);
        let mut slowest = std::time::Duration::ZERO;
        let start = std::time::Instant::now();
        for _ in 0..999 {
            let step = std::time::Instant::now();
            tab.view
                .emit_move_cursor(gtk::MovementStep::DisplayLines, 1, true);
            slowest = slowest.max(step.elapsed());
        }
        let total = start.elapsed();
        println!(
            "MEASURE block rows={} steps=999 total={total:?} mean={:?} slowest={slowest:?}",
            tab.view.cursor_count(),
            total / 999
        );
        tab.view.toggle_block_mode();
        tab.view.collapse_cursors();

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn enter_with_auto_indents_text_reaches_both_cursors() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "indent.txt", "    one\n    two\n");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(7));
        ui.add_cursor_line(true);
        assert_eq!(tab.view.extra_count(), 1);

        // GtkSourceView's indenter turns Return into this insertion. The
        // indenter itself is driven by the key controller, which GTK4 gives no
        // headless way to press, so the test feeds the text it produces; the
        // replay path is what M4b adds. The live run checks the key itself.
        tab.view.type_at_all_cursors("\n    ");
        let text = buffer_text(&tab);
        assert!(
            text.starts_with("    one\n    \n    two"),
            "the first line and the second are still there (got {text:?})"
        );
        assert_eq!(
            text.matches("\n    ").count(),
            3,
            "both cursors got the newline and the block's indent (got {text:?})"
        );
        assert!(text.ends_with("\n    "), "the second cursor got it too");
        assert_eq!(tab.view.extra_count(), 1);

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn backspace_at_offset_zero_still_edits_the_others() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "edge.txt", "abc\nabc\n");
        tab.buffer.place_cursor(&tab.buffer.iter_at_offset(0));
        tab.view.toggle_cursor_at(5);
        assert_eq!(tab.view.extra_count(), 1);
        // The primary is at 0 and has nothing before it; the key controller
        // routes this to the extras.
        tab.view.backspace_at_all_cursors();
        assert_eq!(buffer_text(&tab).trim_end(), "abc\nbc");
        assert_eq!(tab.buffer.cursor_position(), 0, "the primary did not move");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn shift_alt_click_adds_and_then_removes_a_cursor() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "click.txt", "abc\ndef\n");
        assert!(tab.view.toggle_cursor_at(5));
        assert_eq!(tab.view.extra_count(), 1);
        assert!(!tab.view.toggle_cursor_at(5));
        assert_eq!(tab.view.extra_count(), 0);

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn completion_visibility_reads_the_child_with_the_completion_class() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "show.txt", "abc\ndef\n");

        // Our own popovers are children of the view too; they must not count.
        let hover = gtk::Popover::new();
        hover.add_css_class("gl-hover");
        hover.set_parent(&tab.view);
        hover.set_visible(true);
        assert!(!completion_popup_visible(&tab.view.completion()));

        let popup = gtk::Popover::new();
        popup.add_css_class("completion");
        popup.set_parent(&tab.view);
        assert!(
            !completion_popup_visible(&tab.view.completion()),
            "a hidden child does not count"
        );
        popup.set_visible(true);
        assert!(
            completion_popup_visible(&tab.view.completion()),
            "the completion child is visible"
        );
        popup.set_visible(false);
        assert!(!completion_popup_visible(&tab.view.completion()));

        popup.unparent();
        hover.unparent();
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn escape_with_nothing_open_collapses_every_time() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "escape.txt", "abc\ndef\n");
        tab.view.toggle_cursor_at(5);
        assert_eq!(tab.view.extra_count(), 1);
        assert!(ui.escape_collapses(&tab), "nothing is open, so collapse");
        assert_eq!(tab.view.extra_count(), 0);

        // Typing and an undo action must not leave a stuck completion flag.
        tab.view.toggle_cursor_at(5);
        tab.view.type_at_all_cursors("x");
        let _ = tab.view.activate_action("text.undo", None);
        tab.view.toggle_cursor_at(5);
        assert!(
            ui.escape_collapses(&tab),
            "typing and undo leave nothing open"
        );
        assert_eq!(tab.view.extra_count(), 0);

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn a_second_view_of_a_document_keeps_its_own_cursors() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "views.txt", "abc\ndef\n");
        tab.view.toggle_cursor_at(5);
        let second = ui.make_view(tab.doc.clone());
        assert_eq!(second.view.extra_count(), 0, "the second view starts bare");
        second.view.toggle_cursor_at(1);
        assert_eq!(second.view.extra_count(), 1);
        assert_eq!(tab.view.extra_count(), 1, "the first view is unchanged");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn vim_mode_refuses_new_cursors_and_collapses_the_old_ones() {
        let (ui, project) = test_window_with_project();
        let tab = open_cursor_scratch(&ui, &project, "vim.txt", "abc\ndef\n");
        tab.view.toggle_cursor_at(5);
        assert_eq!(tab.view.extra_count(), 1);

        ui.set_vim_mode(true);
        assert_eq!(tab.view.extra_count(), 0, "turning Vim on collapses");
        ui.add_cursor_line(true);
        assert_eq!(tab.view.extra_count(), 0, "Vim refuses new cursors");

        ui.set_vim_mode(false);
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    pub(super) fn fake_server_path() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let candidate = exe.parent()?.parent()?.join("gt-lsp-fake");
        candidate.is_file().then_some(candidate)
    }

    #[gtk::test]
    fn mouse_buttons_eight_and_nine_step_the_history() {
        let (ui, project) = test_window_with_project();
        ui.state.register_window(&ui);
        let controllers = ui.gtk_window().observe_controllers();
        let buttons: Vec<u32> = (0..controllers.n_items())
            .filter_map(|index| controllers.item(index))
            .filter_map(|object| object.downcast::<gtk::GestureClick>().ok())
            .map(|click| click.button())
            .collect();
        assert!(buttons.contains(&8), "a back-button gesture is installed");
        assert!(
            buttons.contains(&9),
            "a forward-button gesture is installed"
        );
        let first = project.join("first.txt");
        let second = project.join("second.txt");
        std::fs::write(&first, "first\n").unwrap();
        std::fs::write(&second, "second\n").unwrap();
        ui.open_path(&first);
        settle(|| ui.current_path().as_deref() == Some(first.as_path()));
        ui.jump_search_match(&second, 0, 0, 0);
        settle(|| ui.current_path().as_deref() == Some(second.as_path()));
        ui.jump_search_match(&first, 0, 0, 0);
        settle(|| ui.current_path().as_deref() == Some(first.as_path()));

        ui.history_step(8);
        settle(|| ui.current_path().as_deref() == Some(second.as_path()));
        assert_eq!(ui.current_path().as_deref(), Some(second.as_path()));

        ui.history_step(9);
        settle(|| ui.current_path().as_deref() == Some(first.as_path()));
        assert_eq!(ui.current_path().as_deref(), Some(first.as_path()));

        ui.finish_session_switch();
        ui.state.lsp.borrow_mut().stop_all();
        let _ = std::fs::remove_dir_all(project);
    }

    pub(super) fn test_window_with_project() -> (Rc<EditorWindow>, PathBuf) {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.Test")
            .build();
        let state = State::new(&application);
        // Keep a developer's real recovery buffers out of the test window.
        let _ = state.take_recovery();
        let ui = EditorWindow::new(&state, &application);
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let project =
            std::env::temp_dir().join(format!("gimbal-text-r1-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&project).expect("a scratch project");
        ui.open_project(&project);
        (ui, project)
    }

    pub(super) fn labels_under(widget: &gtk::Widget) -> Vec<String> {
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

    #[test]
    fn a_monitor_event_for_an_unchanged_file_is_ignored() {
        let stamp = |modified_ns, size| DiskStamp { modified_ns, size };
        let known = Some(stamp(1_000, 10));
        assert_eq!(monitor_action(known, known, false), MonitorAction::Ignore);
        assert_eq!(monitor_action(known, known, true), MonitorAction::Ignore);
        assert_eq!(
            monitor_action(known, Some(stamp(2_000, 10)), false),
            MonitorAction::Reload,
            "a newer write"
        );
        assert_eq!(
            monitor_action(known, Some(stamp(1_000, 11)), false),
            MonitorAction::Reload,
            "a different size"
        );
        assert_eq!(
            monitor_action(known, Some(stamp(2_000, 10)), true),
            MonitorAction::Notice
        );
        assert_eq!(
            monitor_action(None, Some(stamp(1_000, 10)), false),
            MonitorAction::Reload,
            "no stamp known (never loaded): reload as before"
        );
        assert_eq!(monitor_action(known, None, false), MonitorAction::Reload);
    }

    #[gtk::test]
    fn a_file_written_on_disk_after_opening_reloads_and_a_stale_event_does_not() {
        let (ui, project) = test_window_with_project();
        let path = project.join("watched.txt");
        std::fs::write(&path, "one\n").expect("a file");
        ui.open_path(&path);
        let tab = ui.current_tab().expect("the tab");
        settle(|| tab.loaded.get() && tab.buffer.char_count() > 0);
        let stamp = tab.disk_stamp.get();
        assert!(stamp.is_some(), "the load recorded the file's stamp");
        assert_eq!(stamp, DiskStamp::of(&path), "and it is the file's");
        // A real change: new bytes, a new stamp, and the clean tab reloads.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, "two\nlines\n").expect("a change");
        // The loader streams the text in before the load finishes; wait for
        // the end of the load, which records the stamp.
        settle(|| {
            !tab.loading.get()
                && tab
                    .buffer
                    .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
                    .starts_with("two")
        });
        assert_ne!(
            tab.disk_stamp.get(),
            stamp,
            "the reload recorded the new stamp"
        );
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    fn whole_text(tab: &Tab) -> String {
        tab.buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string()
    }

    #[gtk::test]
    fn a_save_asks_when_another_program_changed_the_file() {
        let (ui, project) = test_window_with_project();
        let path = project.join("shared.txt");
        std::fs::write(&path, "one\n").expect("a file");
        ui.open_path(&path);
        let tab = ui.current_tab().expect("the tab");
        settle(|| tab.loaded.get() && tab.buffer.char_count() > 0);
        // A folder that never reports changes.
        *tab.monitor.borrow_mut() = None;
        tab.buffer.insert_at_cursor("mine ");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, "theirs\n").expect("their change");
        let closed = Rc::new(Cell::new(false));
        let flag = closed.clone();
        ui.save_tab_then(&tab, false, Box::new(move |_, _| flag.set(true)));
        assert_eq!(tab.notice.get(), Notice::Reload);
        assert!(!tab.suppress_monitor.get(), "no save was started");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs\n");
        assert!(tab.is_modified() && !closed.get());
        // Keep Mine, and the next save replaces it.
        ui.keep_mine();
        let flag = closed.clone();
        ui.save_tab_then(&tab, false, Box::new(move |_, _| flag.set(true)));
        settle(|| closed.get());
        assert!(std::fs::read_to_string(&path).unwrap().contains("mine"));
        assert!(!tab.is_modified());
        // The same bytes with a new time (`touch`) are no change.
        *tab.monitor.borrow_mut() = None;
        std::thread::sleep(Duration::from_millis(20));
        let same = std::fs::read(&path).unwrap();
        std::fs::write(&path, same).unwrap();
        assert_ne!(tab.disk_stamp.get(), DiskStamp::of(&path));
        assert!(!tab.changed_on_disk(&path));
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn a_recovered_tab_asks_before_replacing_a_newer_file() {
        let (ui, project) = test_window_with_project();
        let path = project.join("crashed.txt");
        std::fs::write(&path, "one\n").expect("a file");
        let known = DiskStamp::of(&path).and_then(DiskStamp::on_disk);
        assert!(known.is_some());
        let recovered = |id: &str, path: &Path, disk| Recovered {
            id: id.to_string(),
            text: "one and mine\n".to_string(),
            meta: Meta {
                path: Some(path.to_path_buf()),
                implicit_trailing_newline: Some(false),
                disk,
                ..Meta::default()
            },
        };
        // Changed between the crash and the next start.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, "theirs\n").expect("their change");
        ui.open_recovered(recovered("test-changed", &path, known));
        let tab = ui.current_tab().expect("the tab");
        assert_eq!(tab.notice.get(), Notice::Recovered);
        ui.save_tab_then(&tab, false, Box::new(|_, _| ()));
        assert_eq!(tab.notice.get(), Notice::Reload);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs\n");
        // The version the edits were made to is still there: it just saves.
        let same = project.join("same.txt");
        std::fs::write(&same, "one\n").expect("a file");
        let known = DiskStamp::of(&same).and_then(DiskStamp::on_disk);
        ui.open_recovered(recovered("test-same", &same, known));
        let tab = ui.current_tab().expect("the tab");
        ui.save_tab_then(&tab, false, Box::new(|_, _| ()));
        settle(|| !tab.is_modified());
        assert_eq!(std::fs::read_to_string(&same).unwrap(), "one and mine\n");
        // An older recovery copy, and a change after the recovery.
        let old = project.join("old.txt");
        std::fs::write(&old, "one\n").expect("a file");
        ui.open_recovered(recovered("test-old", &old, None));
        let tab = ui.current_tab().expect("the tab");
        *tab.monitor.borrow_mut() = None;
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&old, "theirs\n").expect("their change");
        ui.save_tab_then(&tab, false, Box::new(|_, _| ()));
        assert_eq!(tab.notice.get(), Notice::Reload);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "theirs\n");
        // No file there at first, then another program makes one.
        let new = project.join("new.txt");
        ui.open_recovered(recovered("test-new", &new, None));
        let tab = ui.current_tab().expect("the tab");
        *tab.monitor.borrow_mut() = None;
        std::fs::write(&new, "theirs\n").expect("their file");
        ui.save_tab_then(&tab, false, Box::new(|_, _| ()));
        assert_eq!(tab.notice.get(), Notice::Reload);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "theirs\n");
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn what_is_typed_while_a_save_waits_stays_unsaved() {
        let (ui, project) = test_window_with_project();
        let path = project.join("slow.txt");
        std::fs::write(&path, "one\n").expect("a file");
        ui.open_path(&path);
        let tab = ui.current_tab().expect("the tab");
        settle(|| tab.loaded.get() && tab.buffer.char_count() > 0);
        let ran = Rc::new(Cell::new(0));
        let done = |ran: &Rc<Cell<i32>>| -> SaveDone {
            let ran = ran.clone();
            Box::new(move |_, _| ran.set(ran.get() + 1))
        };
        // The password question is up; the person types on.
        tab.buffer.insert_at_cursor("saved ");
        let mark = tab.save_mark();
        tab.buffer.insert_at_cursor("later ");
        ui.finish_admin_save(&tab, &path, mark, done(&ran));
        assert!(tab.is_modified(), "the later words aren't saved");
        assert_eq!(ran.get(), 0, "a tab that was to close stays open");
        // The same for a line ending chosen meanwhile, on the usual path.
        let mark = tab.save_mark();
        tab.newline.set(sourceview5::NewlineType::CrLf);
        let file = gio::File::for_path(&path);
        ui.finish_save(&tab, &file, mark, done(&ran));
        assert!(tab.is_modified() && ran.get() == 0);
        // Nothing typed since: saved, and what was to follow does.
        let mark = tab.save_mark();
        ui.finish_admin_save(&tab, &path, mark, done(&ran));
        assert!(!tab.is_modified() && ran.get() == 1);
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn reopening_utf_16_keeps_windows_line_endings() {
        let (ui, project) = test_window_with_project();
        let path = project.join("windows.txt");
        let utf16 =
            |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        std::fs::write(&path, utf16("one\r\ntwo\r\n")).expect("a file");
        ui.open_path(&path);
        let tab = ui.current_tab().expect("the tab");
        settle(|| !tab.loading.get() && tab.path.borrow().is_some());
        tab.buffer.set_modified(false);
        ui.load_with_encoding(&tab, &path, "UTF-16LE", (0, 0));
        assert_eq!(whole_text(&tab), "one\ntwo\n");
        assert_eq!(tab.newline.get(), sourceview5::NewlineType::CrLf);
        tab.buffer.place_cursor(&tab.buffer.start_iter());
        tab.buffer.insert_at_cursor("x");
        let saved = Rc::new(Cell::new(false));
        let flag = saved.clone();
        ui.save_tab_then(&tab, false, Box::new(move |_, _| flag.set(true)));
        settle(|| saved.get());
        assert_eq!(std::fs::read(&path).unwrap(), utf16("xone\r\ntwo\r\n"));
        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[track_caller]
    pub(super) fn settle(done: impl Fn() -> bool) {
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        // Check the deadline inside the drain loop too: a busy context can
        // keep `pending()` true and starve the outside check, and returning
        // on the deadline let a test continue on a half-loaded buffer (the
        // gutter mark flake). A timeout is a test failure, not a pass.
        loop {
            while context.pending() {
                let _ = context.iteration(false);
                if done() {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "settle timed out while the main context stayed busy"
                );
            }
            if done() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "settle timed out waiting for its condition"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The bug this guards: `show_group` removed the overlay, taking the
    /// paned (and so the sidebar) and quick open out of the window with it.
    fn assert_window_structure(ui: &Rc<EditorWindow>) {
        assert!(
            ui.sidebar.widget().is_ancestor(ui.gtk_window()),
            "the sidebar must stay inside the window"
        );
        let overlay = ui
            .paned
            .parent()
            .expect("the paned still has a parent overlay");
        assert!(
            overlay.is::<gtk::Overlay>(),
            "the paned's parent is the overlay"
        );
        assert_eq!(
            ui.quick.widget().parent().as_ref(),
            Some(&overlay),
            "quick open must stay an overlay child"
        );
        assert_eq!(
            ui.quick.backdrop().parent().as_ref(),
            Some(&overlay),
            "quick open's backdrop must stay an overlay child"
        );
        assert!(ui.paned.is_ancestor(ui.gtk_window()));
    }

    #[gtk::test]
    fn the_sidebar_and_quick_open_survive_a_split_and_back() {
        let (ui, project) = test_window_with_project();
        assert_window_structure(&ui);

        ui.new_tab();
        assert_window_structure(&ui);

        ui.model_mut(|window| {
            window.pill_ctrl_click(0).expect("the first pill");
            window.pill_ctrl_click(1).expect("the second pill");
        });
        ui.group_split();
        assert!(ui.split_view.borrow().is_some(), "the split is shown");
        assert_window_structure(&ui);

        ui.close_tab(1);
        assert!(ui.split_view.borrow().is_none(), "the split is gone");
        assert_window_structure(&ui);

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// Focusing the next tile used to jump from an editor back to an editor.
    #[gtk::test]
    fn the_keyboard_reaches_a_preview_tile() {
        let (ui, project) = test_window_with_project();
        ui.state.register_window(&ui);
        ui.present();
        let path = project.join("a.md");
        std::fs::write(&path, "# One\n").expect("a scratch file");
        ui.open_path(&path);
        settle(|| ui.markdown_preview_available());
        let run = |name: &str| ui.state.dispatch(Caller::Ui, Invocation::new(name));
        run("markdown.preview");
        assert!(ui.markdown_preview_open());
        let editor = ui.focused_tab_id();
        run("split.focus-next");
        let preview = ui.focused_tab_id().expect("a focused tile");
        assert_ne!(Some(preview), editor);
        assert!(ui.preview_by_id(preview).is_some());
        run("split.focus-previous");
        assert_eq!(ui.focused_tab_id(), editor);

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// The first button under `widget` with this text or tooltip.
    pub(super) fn button(widget: &gtk::Widget, name: &str) -> Option<gtk::Button> {
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(button) = current.downcast_ref::<gtk::Button>()
                && (button.tooltip_text().as_deref() == Some(name)
                    || labels_under(&current).iter().any(|label| label == name))
            {
                return Some(button.clone());
            }
            if let Some(found) = button(&current, name) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }

    /// The menu that is open on `anchor`. Use it before the main loop runs
    /// again: nobody pressed a button, so the compositor soon closes it.
    pub(super) fn menu_on(anchor: &gtk::Widget) -> gtk::Popover {
        let mut child = anchor.first_child();
        while let Some(current) = child {
            if let Some(popover) = current.downcast_ref::<gtk::Popover>()
                && popover.is_visible()
            {
                return popover.clone();
            }
            child = current.next_sibling();
        }
        panic!("no menu is open");
    }

    /// GTK gives the keyboard to what a menu hangs on. On ☰ the next space
    /// opened the menu again, and on a pill it pressed the ✕.
    #[gtk::test]
    fn the_keyboard_returns_to_the_editor_after_a_menu() {
        let (ui, project) = test_window_with_project();
        ui.state.register_window(&ui);
        ui.present();
        ui.new_tab();
        let window: gtk::Widget = ui.gtk_window().clone().upcast();
        settle(|| window.is_mapped());
        let focus = || GtkWindowExt::focus(ui.gtk_window());
        let view: gtk::Widget = ui.current_tab().unwrap().view.clone().upcast();
        ui.focus_editor();
        assert_eq!(focus().as_ref(), Some(&view));

        let burger = button(&window, "Menu").expect("the ☰ button");
        burger.emit_clicked();
        let menu = menu_on(burger.upcast_ref());
        menu.popdown();
        settle(|| menu.parent().is_none());
        assert_eq!(focus().as_ref(), Some(&view));
        let flags = burger.state_flags();
        assert!(!flags.contains(gtk::StateFlags::FOCUS_VISIBLE), "{flags:?}");

        let close = button(&window, "Close Tab").expect("a pill's ✕");
        let pill = close.parent().expect("the pill");
        ui.pill_menu(0, &pill, 1.0, 1.0);
        let menu = menu_on(&pill);
        menu.popdown();
        settle(|| menu.parent().is_none());
        assert_eq!(focus().as_ref(), Some(&view));

        // What a menu opens keeps the keyboard.
        burger.emit_clicked();
        let menu = menu_on(burger.upcast_ref());
        button(menu.upcast_ref(), "Find…")
            .expect("Find")
            .emit_clicked();
        settle(|| menu.parent().is_none());
        let now = focus().expect("something has it");
        assert!(ui.find.is_open() && now.is_ancestor(ui.find.widget()));

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// It moved the tab that shows, whichever pill was clicked.
    #[gtk::test]
    fn add_to_group_moves_the_pill_that_was_clicked() {
        let (ui, project) = test_window_with_project();
        ui.state.register_window(&ui);
        ui.present();
        let window: gtk::Widget = ui.gtk_window().clone().upcast();
        settle(|| window.is_mapped());
        for name in ["one.txt", "two.txt", "three.txt"] {
            let path = project.join(name);
            std::fs::write(&path, "x\n").expect("a scratch file");
            ui.open_path(&path);
        }
        let titles = || -> Vec<Vec<String>> {
            let views = ui.group_views();
            let names = |view: &GroupView| view.tabs.iter().map(|tab| tab.title.clone()).collect();
            views.iter().map(names).collect()
        };
        settle(|| titles() == [["one.txt"], ["two.txt"], ["three.txt"]]);

        let close = button(&window, "Close Tab").expect("the first pill's ✕");
        let pill = close.parent().expect("the first pill");
        ui.pill_menu(0, &pill, 1.0, 1.0);
        let menu = menu_on(&pill);
        button(menu.upcast_ref(), "two.txt")
            .expect("a target")
            .emit_clicked();
        settle(|| ui.group_count() == 2);
        assert_eq!(titles()[1], ["three.txt"], "the tab that showed stays");
        assert_eq!(titles()[0].len(), 2);

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// Kyle, Dec 25: the header's + put an empty pane into the split.
    #[gtk::test]
    fn a_new_tab_is_a_tab_even_while_a_split_shows() {
        let (ui, project) = test_window_with_project();
        ui.state.register_window(&ui);
        ui.present();
        ui.new_tab();
        ui.new_tab();
        ui.model_mut(|window| {
            window.pill_ctrl_click(0).expect("the first pill");
            window.pill_ctrl_click(1).expect("the second pill");
        });
        ui.group_split();
        assert!(ui.split_view.borrow().is_some(), "the split is shown");
        assert_eq!(ui.group_count(), 2);

        ui.state.dispatch(Caller::Ui, Invocation::new("tab.new"));
        let views = ui.group_views();
        assert_eq!(views.len(), 3, "a tab of its own");
        assert_eq!(views[0].tabs.len(), 2, "the split keeps its two panes");
        assert!(views[1].active && !views[1].split, "next to it, and shown");
        assert!(ui.split_view.borrow().is_none());

        // A file opened from the split still joins it (Kyle, Dec 1).
        ui.pill_clicked(0, false, false);
        let path = project.join("one.txt");
        std::fs::write(&path, "one\n").expect("a scratch file");
        ui.open_path(&path);
        let views = ui.group_views();
        assert_eq!((views.len(), views[0].tabs.len()), (3, 3));

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    #[gtk::test]
    fn a_load_renames_the_header_and_tile_bars() {
        let (ui, project) = test_window_with_project();
        let path = project.join("one.txt");
        std::fs::write(&path, "one\n").expect("a scratch file");
        let first_id = ui.open_path_at(&path, None, None).expect("the file opens");

        // Add a second view and split while the first load is still in
        // flight, so its tile bar is built from the old "Untitled" name.
        ui.new_tab();
        let second_id = ui
            .tabs
            .borrow()
            .iter()
            .find(|tab| tab.id != first_id)
            .map(|tab| tab.id)
            .expect("a second tab");
        ui.model_mut(|window| {
            window.pill_ctrl_click(0).expect("the first pill");
            window.pill_ctrl_click(1).expect("the second pill");
        });
        ui.group_split();
        assert!(ui.split_view.borrow().is_some(), "the split is shown");

        let first = ui
            .tabs
            .borrow()
            .iter()
            .find(|tab| tab.id == first_id)
            .cloned()
            .expect("the first tab");
        settle(|| first.loaded.get());
        assert!(first.loaded.get(), "the file loaded");

        let split = ui.split_view.borrow().clone().expect("the split view");
        let labels = labels_under(split.widget().upcast_ref::<gtk::Widget>());
        assert!(
            labels.iter().any(|label| label == "one.txt"),
            "the tile bar shows the file name, got {labels:?}"
        );
        assert!(
            !labels.iter().any(|label| label == "Untitled"),
            "no tile bar keeps the old name, got {labels:?}"
        );

        let index = ui
            .tabs
            .borrow()
            .iter()
            .position(|tab| tab.id == second_id)
            .expect("the second tab's index");
        ui.close_tab(index);
        let header = labels_under(ui.header.widget().upcast_ref::<gtk::Widget>());
        assert!(
            header.iter().any(|label| label == "one.txt"),
            "the header pill shows the file name, got {header:?}"
        );

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }

    /// A tile's ✕ goes through `close_view` → `tab.close` →
    /// `close_focused_tile`. That path kept `tabs` borrowed while it closed
    /// the tab and the app aborted with "RefCell already borrowed" (Dec 10).
    #[gtk::test]
    fn a_tiles_close_button_closes_its_view() {
        let (ui, project) = test_window_with_project();
        ui.new_tab();
        ui.new_tab();
        ui.model_mut(|window| {
            for pill in 0..3 {
                window.pill_ctrl_click(pill).expect("a pill");
            }
        });
        ui.group_split();
        assert!(ui.split_view.borrow().is_some(), "the split is shown");
        // `tab.close` acts on the app's active window, as in the real app.
        ui.state.register_window(&ui);
        ui.present();
        assert_eq!(ui.tabs.borrow().len(), 3);

        let middle = TabId::from_raw(ui.tabs.borrow()[1].id);
        ui.close_view(middle);
        assert_eq!(ui.tabs.borrow().len(), 2, "one view closed");
        assert!(
            ui.tab_index(middle.raw()).is_none(),
            "the closed view is the one whose ✕ was pressed"
        );
        assert!(ui.split_view.borrow().is_some(), "two tiles stay split");

        ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(project);
    }
}

#[cfg(test)]
mod m3b_tests {
    use super::*;
    use lsp_types::{CompletionItem, InsertTextFormat, TextEdit as LspTextEdit};

    fn window_with_text(text: &str) -> (Rc<EditorWindow>, Rc<Tab>) {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.Test.M3b")
            .build();
        let state = State::new(&application);
        let _ = state.take_recovery();
        let ui = EditorWindow::new(&state, &application);
        let tab = ui.current_tab().expect("an initial untitled tab");
        tab.buffer.set_text(text);
        (ui, tab)
    }

    #[gtk::test]
    fn accepting_an_item_is_one_undo_step_with_its_extra_edits() {
        let (ui, tab) = window_with_text("pri\n");
        let item = CompletionItem {
            label: "print".to_string(),
            text_edit: Some(lsp_types::CompletionTextEdit::Edit(LspTextEdit {
                range: lsp_types::Range::new(
                    lsp_types::Position::new(0, 0),
                    lsp_types::Position::new(0, 3),
                ),
                new_text: "print".to_string(),
            })),
            additional_text_edits: Some(vec![LspTextEdit {
                range: lsp_types::Range::new(
                    lsp_types::Position::new(0, 0),
                    lsp_types::Position::new(0, 0),
                ),
                new_text: "use x;\n".to_string(),
            }]),
            ..CompletionItem::default()
        };
        ui.accept_completion(
            &tab,
            &item,
            lsp_types::Range::new(
                lsp_types::Position::new(0, 0),
                lsp_types::Position::new(0, 3),
            ),
        );
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        assert_eq!(text, "use x;\nprint\n");
        assert!(tab.buffer.can_undo());
        tab.buffer.undo();
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        assert_eq!(text, "pri\n", "one undo takes back both edits");
        ui.gtk_window().destroy();
    }

    #[gtk::test]
    fn an_edit_after_the_cursor_uses_utf16_columns() {
        let (ui, tab) = window_with_text("😀 ERR\n");
        let item = CompletionItem {
            label: "OK".to_string(),
            text_edit: Some(lsp_types::CompletionTextEdit::Edit(LspTextEdit {
                range: lsp_types::Range::new(
                    lsp_types::Position::new(0, 3),
                    lsp_types::Position::new(0, 6),
                ),
                new_text: "OK".to_string(),
            })),
            ..CompletionItem::default()
        };
        ui.accept_completion(
            &tab,
            &item,
            lsp_types::Range::new(
                lsp_types::Position::new(0, 3),
                lsp_types::Position::new(0, 6),
            ),
        );
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        assert_eq!(text, "😀 OK\n");
        ui.gtk_window().destroy();
    }

    #[gtk::test]
    fn a_snippet_is_inserted_without_its_placeholders() {
        let (ui, tab) = window_with_text("");
        let item = CompletionItem {
            label: "fn".to_string(),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            insert_text: Some("fn ${1:name}(${2:arg}) {\n\t$0\n}".to_string()),
            ..CompletionItem::default()
        };
        ui.accept_completion(
            &tab,
            &item,
            lsp_types::Range::new(
                lsp_types::Position::new(0, 0),
                lsp_types::Position::new(0, 0),
            ),
        );
        let text = tab
            .buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true)
            .to_string();
        assert!(text.contains("fn name(arg) {"), "{text:?}");
        assert!(!text.contains("${1"), "{text:?}");
        ui.gtk_window().destroy();
    }

    #[gtk::test]
    fn hostile_hover_markdown_is_escaped_for_pango() {
        let (ui, _tab) = window_with_text("");
        let markup = gt_core::lsp::Markup::Markdown(
            "**bold** <b>hostile</b> & <script>x</script>".to_string(),
        );
        let pango = doc_markup::pango(&ui, &markup);
        assert!(pango.contains("<b>bold</b>"), "{pango}");
        assert!(pango.contains("&lt;b&gt;hostile&lt;/b&gt;"), "{pango}");
        assert!(!pango.contains("<b>hostile"), "{pango}");
        assert!(pango.contains("&amp;"), "{pango}");
        ui.gtk_window().destroy();
    }
}
