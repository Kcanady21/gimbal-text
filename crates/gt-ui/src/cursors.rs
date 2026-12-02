// SPDX-License-Identifier: GPL-3.0-or-later
//! M4b: the editor view that draws and edits at every cursor.
//!
//! GtkTextView has one insert mark and one selection. This subclass keeps the
//! primary there and stores the extra cursors as buffer marks, so every edit
//! in every view of the same document (and every language-server edit) moves
//! them without a mapping pass. The pure model in `gt_core::cursors` plans
//! edits and answers "the same display column on the line above".
//!
//! Typing reaches GtkTextView through the input method's commit, which is not
//! a vfunc. The spike therefore watches the buffer's `insert-text` and
//! `delete-range` signals during a user edit at the primary cursor and
//! replays the same edit at the extras (approach A in the brief). Everything
//! GtkSourceView does for the primary (auto-indent, bracket pairs, overwrite,
//! the input method's commit) is therefore preserved, and the replay happens
//! inside GTK's own user action, so one Ctrl+Z undoes all of it.

use std::cell::{Cell, RefCell};

thread_local! {
    /// Any view replaying an edit. GTK is single-threaded, and the flag stops
    /// a second view of the same document from answering the first view's
    /// keystroke (and every replayed edit from replaying again).
    static REPLAYING: Cell<bool> = const { Cell::new(false) };
}

use gt_core::cursors::{
    CursorSet, DeleteDirection, DeleteRequest, DeleteUnit, Key, KeyAction, KeyEdit, KeyPlan,
    Modifiers, Selection, nearest_offset,
};
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, pango, prelude::*};
use sourceview5::prelude::*;
use sourceview5::subclass::prelude::*;

/// One extra cursor's two marks. A collapsed cursor's marks coincide; the
/// right gravity (the default) makes both follow text inserted at them.
pub struct Extra {
    anchor: gtk::TextMark,
    head: gtk::TextMark,
}

impl Extra {
    fn anchor_offset(&self, buffer: &sourceview5::Buffer) -> usize {
        buffer.iter_at_mark(&self.anchor).offset().max(0) as usize
    }

    fn head_offset(&self, buffer: &sourceview5::Buffer) -> usize {
        buffer.iter_at_mark(&self.head).offset().max(0) as usize
    }

    fn start(&self, buffer: &sourceview5::Buffer) -> usize {
        self.anchor_offset(buffer).min(self.head_offset(buffer))
    }

    fn end(&self, buffer: &sourceview5::Buffer) -> usize {
        self.anchor_offset(buffer).max(self.head_offset(buffer))
    }

    fn selection(&self, buffer: &sourceview5::Buffer) -> Selection {
        Selection::new(self.anchor_offset(buffer), self.head_offset(buffer))
    }
}

/// One buffered primary edit, waiting for the idle that replays it.
pub enum PendingEdit {
    Insert(String),
    Delete(DeleteRequest),
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct GimbalView {
        pub extras: RefCell<Vec<Extra>>,
        pub pending: RefCell<Vec<PendingEdit>>,
        pub armed: Cell<bool>,
        pub idle: RefCell<Option<glib::SourceId>>,
        pub plan: Cell<Option<KeyPlan>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GimbalView {
        const NAME: &'static str = "GimbalView";
        type Type = super::GimbalView;
        type ParentType = sourceview5::View;
    }

    impl ObjectImpl for GimbalView {
        fn constructed(&self) {
            // GtkSourceView builds its completion here; a subclass must chain.
            self.parent_constructed();
        }
    }

    impl WidgetImpl for GimbalView {}

    impl TextViewImpl for GimbalView {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            super::draw(self.obj().upcast_ref(), layer, &snapshot);
        }
    }

    impl ViewImpl for GimbalView {}
}

glib::wrapper! {
    /// The `sourceview5::View` every Gimbal Text editor uses.
    pub struct GimbalView(ObjectSubclass<imp::GimbalView>)
        @extends sourceview5::View, gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
                    gtk::Scrollable;
}

impl GimbalView {
    /// A view with no buffer yet.
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// A view over `buffer`, with the cursor set's signals installed.
    pub fn with_buffer(buffer: &sourceview5::Buffer) -> Self {
        let view = Self::new();
        view.set_buffer(Some(buffer));
        view.install();
        view
    }

    fn install(&self) {
        let buffer = self.buffer();
        let weak = self.downgrade();
        buffer.connect_insert_text(move |buffer, location, text| {
            let Some(view) = weak.upgrade() else {
                return;
            };
            view.record_insert(buffer, location, text);
        });
        let weak = self.downgrade();
        buffer.connect_delete_range(move |buffer, start, end| {
            let Some(view) = weak.upgrade() else {
                return;
            };
            view.record_delete(buffer, start, end);
        });
        let weak = self.downgrade();
        buffer.connect_undo(move |_| {
            if let Some(view) = weak.upgrade() {
                view.collapse_cursors();
            }
        });
        let weak = self.downgrade();
        buffer.connect_redo(move |_| {
            if let Some(view) = weak.upgrade() {
                view.collapse_cursors();
            }
        });

        // The key controller only carries out the pure plan. Plain movement
        // drops the extras and lets GTK move the primary. Backspace at offset
        // 0 and Delete at the end have no primary buffer edit to replay, so
        // they are handled here. Shortcuts (Ctrl+Z, Ctrl+S, ...) do not arm,
        // because GtkTextHistory disables undo while a user action is open.
        let weak = self.downgrade();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let buffer = view.buffer();
            let primary_has_selection = buffer.selection_bounds().is_some();
            let at_start = !primary_has_selection && buffer.cursor_position() <= 0;
            let at_end = !primary_has_selection && buffer.cursor_position() >= buffer.char_count();
            let plan = gt_core::cursors::key_plan(
                key_from_gdk(key),
                modifiers_from_gdk(state),
                view.extra_count() > 0,
                primary_has_selection,
                at_start,
                at_end,
            );
            view.imp().plan.set(Some(plan));
            if plan.arm {
                view.arm();
            } else {
                // A non-editing key must never ride on an action that is still
                // open, or undo and redo stay disabled.
                view.flush();
            }
            match plan.action {
                KeyAction::CollapseThenProceed => {
                    crate::log_verbose!("cursors", "a plain movement key collapsed");
                    view.collapse_cursors();
                    glib::Propagation::Proceed
                }
                KeyAction::DeleteAtExtras(request) => {
                    view.delete_at_extras(request);
                    glib::Propagation::Stop
                }
                KeyAction::Proceed => glib::Propagation::Proceed,
            }
        });
        self.add_controller(keys);
    }

    pub(crate) fn buffer(&self) -> sourceview5::Buffer {
        gtk::prelude::TextViewExt::buffer(self)
            .downcast::<sourceview5::Buffer>()
            .expect("GimbalView always uses a source buffer")
    }

    /// The primary from GtkTextView plus the marks, as the pure model.
    pub fn cursor_set(&self) -> CursorSet {
        let buffer = self.buffer();
        let mut set = CursorSet::new(primary_selection(&buffer));
        for extra in self.imp().extras.borrow().iter() {
            set.add(extra.selection(&buffer));
        }
        set
    }

    pub fn extra_count(&self) -> usize {
        self.cursor_set().extra_count()
    }

    /// Shift+Alt+Up/Down. The primary stays where it is.
    pub fn add_cursor_line(&self, down: bool) -> bool {
        let buffer = self.buffer();
        let text = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string();
        let width = self.tab_width().max(1) as usize;
        let set = self.cursor_set();
        let Some(selection) = set.line_caret(&text, width, down) else {
            crate::log_verbose!(
                "cursors",
                "no line {} to add a cursor on",
                if down { "below" } else { "above" }
            );
            return false;
        };
        if set.selections().contains(&selection) {
            crate::log_verbose!("cursors", "a cursor is already at {}", selection.head);
            return false;
        }
        self.push_extra(selection);
        crate::log!(
            "cursors",
            "added a cursor {} at offset {} ({} extras)",
            if down { "below" } else { "above" },
            selection.head,
            self.extra_count()
        );
        true
    }

    /// The nearest character offset to a click at buffer coordinates. GTK's
    /// `iter_at_location` returns `None` off the text — past a line's end or
    /// below the last line — so the pure `nearest_offset` fills the gap. A
    /// point past a line's end stops at that line's end; below the last line
    /// it is the end of the buffer.
    pub fn nearest_click_offset(&self, x: i32, y: i32) -> usize {
        let buffer = self.buffer();
        let text = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string();
        let tab_width = self.tab_width().max(1) as usize;
        let (line_start, _) = self.line_at_y(y);
        let (last_y, last_height) = self.line_yrange(&buffer.end_iter());
        if y > last_y + last_height {
            return nearest_offset(&text, buffer.line_count() as usize, 0, tab_width);
        }
        let start_x = self.iter_location(&line_start).x();
        if x <= start_x {
            return line_start.offset().max(0) as usize;
        }
        if let Some(iter) = self.iter_at_location(x, y) {
            return iter.offset().max(0) as usize;
        }
        let line = line_start.line().max(0) as usize;
        nearest_offset(&text, line, usize::MAX, tab_width)
    }

    /// Shift+Alt+click: add a caret, or remove the one already at `offset`.
    pub fn toggle_cursor_at(&self, offset: usize) -> bool {
        let found =
            {
                let buffer = self.buffer();
                self.imp().extras.borrow().iter().position(|extra| {
                    extra.start(&buffer) == offset && extra.end(&buffer) == offset
                })
            };
        if let Some(index) = found {
            let extra = self.imp().extras.borrow_mut().remove(index);
            let buffer = self.buffer();
            buffer.delete_mark(&extra.anchor);
            buffer.delete_mark(&extra.head);
            self.queue_draw();
            crate::log!("cursors", "removed the cursor at offset {offset}");
            return false;
        }
        if self.buffer().cursor_position() == offset as i32 {
            crate::log_verbose!("cursors", "the primary is already at offset {offset}");
            return true;
        }
        self.push_extra(Selection::caret(offset));
        crate::log!(
            "cursors",
            "added a cursor at offset {offset} ({} extras)",
            self.extra_count()
        );
        true
    }

    /// Escape, and the M4 default after undo and redo.
    pub fn collapse_cursors(&self) {
        let extras: Vec<Extra> = self.imp().extras.borrow_mut().drain(..).collect();
        if extras.is_empty() {
            return;
        }
        let buffer = self.buffer();
        for extra in &extras {
            buffer.delete_mark(&extra.anchor);
            buffer.delete_mark(&extra.head);
        }
        self.queue_draw();
        crate::log!(
            "cursors",
            "collapsed to the primary ({} removed)",
            extras.len()
        );
    }

    fn push_extra(&self, selection: Selection) {
        let buffer = self.buffer();
        let anchor =
            buffer.create_mark(None, &buffer.iter_at_offset(selection.anchor as i32), false);
        let head = buffer.create_mark(None, &buffer.iter_at_offset(selection.head as i32), false);
        self.imp().extras.borrow_mut().push(Extra { anchor, head });
        self.merge_extras();
        self.queue_draw();
    }

    /// Drop the marks of any extra that now coincides with, or overlaps, the
    /// primary or an earlier extra. The pure `CursorSet` already merges for
    /// counting; this keeps the raw marks honest so a replay never happens
    /// twice at one offset.
    fn merge_extras(&self) {
        let buffer = self.buffer();
        let primary = primary_selection(&buffer);
        let extras = std::mem::take(&mut *self.imp().extras.borrow_mut());
        if extras.is_empty() {
            return;
        }
        let mut kept = Vec::with_capacity(extras.len());
        let mut ranges = vec![primary];
        let mut removed = 0;
        for extra in extras {
            let selection = extra.selection(&buffer);
            let touches = ranges
                .iter()
                .any(|other| selection.start() <= other.end() && other.start() <= selection.end());
            if touches {
                buffer.delete_mark(&extra.anchor);
                buffer.delete_mark(&extra.head);
                removed += 1;
            } else {
                ranges.push(selection);
                kept.push(extra);
            }
        }
        *self.imp().extras.borrow_mut() = kept;
        if removed > 0 {
            crate::log!(
                "cursors",
                "merged {removed} cursor(s) that met another ({} extras)",
                self.extra_count()
            );
            self.queue_draw();
        }
    }

    // ----- replay ---------------------------------------------------------

    fn replaying(&self) -> bool {
        REPLAYING.with(Cell::get)
    }

    /// Start one user action before GtkTextView handles an editing key, so
    /// the primary edit and the replay at every extra cursor are one undo
    /// step. The actual replay waits for an idle: modifying the buffer inside
    /// `insert-text` invalidates the iterator GtkTextView is about to use.
    fn arm(&self) {
        if self.imp().extras.borrow().is_empty() || self.imp().armed.get() {
            return;
        }
        self.buffer().begin_user_action();
        self.imp().armed.set(true);
        self.schedule_flush();
    }

    fn schedule_flush(&self) {
        if self.imp().idle.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(std::time::Duration::ZERO, move || {
            if let Some(view) = weak.upgrade() {
                view.flush();
            }
        });
        *self.imp().idle.borrow_mut() = Some(id);
    }

    /// Apply the queued primary edits at every extra cursor, then close the
    /// user action. Tests call it directly; the app reaches it from the idle.
    pub(crate) fn flush(&self) {
        *self.imp().idle.borrow_mut() = None;
        let edits = std::mem::take(&mut *self.imp().pending.borrow_mut());
        if !edits.is_empty() {
            REPLAYING.with(|flag| flag.set(true));
            for edit in edits {
                for (start, end) in self.extras_back_to_front() {
                    self.apply_at_extra(start, end, &edit);
                }
                // Two extras can meet during a multi-event key (an overwrite or
                // a bracket pair). Merge before the next event so it is applied
                // once at the shared offset.
                self.merge_extras();
            }
            REPLAYING.with(|flag| flag.set(false));
            self.queue_draw();
        }
        self.imp().plan.set(None);
        if self.imp().armed.replace(false) {
            self.buffer().end_user_action();
        }
    }

    fn apply_at_extra(&self, start: usize, end: usize, edit: &PendingEdit) {
        let buffer = self.buffer();
        match edit {
            PendingEdit::Insert(text) => {
                if end > start {
                    let mut begin = buffer.iter_at_offset(start as i32);
                    let mut finish = buffer.iter_at_offset(end as i32);
                    buffer.delete(&mut begin, &mut finish);
                }
                let mut at = buffer.iter_at_offset(start as i32);
                buffer.insert(&mut at, text);
            }
            PendingEdit::Delete(request) => {
                if end > start {
                    let mut begin = buffer.iter_at_offset(start as i32);
                    let mut finish = buffer.iter_at_offset(end as i32);
                    buffer.delete(&mut begin, &mut finish);
                } else {
                    self.delete_unit(start, *request);
                }
            }
        }
    }

    /// Delete one grapheme or one word before or after `offset`, using
    /// GtkTextIter's own word boundaries for Ctrl+Backspace and Ctrl+Delete.
    fn delete_unit(&self, offset: usize, request: DeleteRequest) {
        let buffer = self.buffer();
        let mut begin = buffer.iter_at_offset(offset as i32);
        let mut finish = begin;
        // The return value means "moved and not at the end", not "moved"; a
        // step onto the last character can return false, so compare offsets.
        match (request.direction, request.unit) {
            (DeleteDirection::Before, DeleteUnit::Grapheme) => {
                begin.backward_cursor_position();
            }
            (DeleteDirection::After, DeleteUnit::Grapheme) => {
                finish.forward_cursor_position();
            }
            (DeleteDirection::Before, DeleteUnit::Word) => {
                begin.backward_word_start();
            }
            (DeleteDirection::After, DeleteUnit::Word) => {
                finish.forward_word_end();
            }
        }
        if begin.offset() != finish.offset() {
            buffer.delete(&mut begin, &mut finish);
        }
    }

    fn record_insert(&self, buffer: &sourceview5::Buffer, location: &gtk::TextIter, text: &str) {
        if self.replaying() || !self.imp().armed.get() {
            return;
        }
        let Some(KeyPlan {
            edit: Some(KeyEdit::Insert { .. }),
            ..
        }) = self.imp().plan.get()
        else {
            return;
        };
        // A user edit at the primary: the insert mark is where the text goes.
        if buffer.cursor_position() != location.offset() {
            return;
        }
        self.imp()
            .pending
            .borrow_mut()
            .push(PendingEdit::Insert(text.to_string()));
        self.schedule_flush();
    }

    fn record_delete(
        &self,
        buffer: &sourceview5::Buffer,
        start: &gtk::TextIter,
        end: &gtk::TextIter,
    ) {
        if self.replaying() || !self.imp().armed.get() {
            return;
        }
        let (from, to) = (start.offset(), end.offset());
        let cursor = buffer.cursor_position();
        let edit = match self.imp().plan.get().and_then(|plan| plan.edit) {
            // Typing over the primary selection: the Insert replay removes
            // each extra's selection itself, so a caret extra must not lose
            // the character before it.
            Some(KeyEdit::Insert {
                replaces_selection: true,
            }) => return,
            // Overwrite mode deletes one character, then inserts.
            Some(KeyEdit::Insert {
                replaces_selection: false,
            }) => PendingEdit::Delete(DeleteRequest::new(
                DeleteDirection::After,
                DeleteUnit::Grapheme,
            )),
            // Backspace/Delete: the key, not the primary's range, says which
            // direction and unit each extra uses.
            Some(KeyEdit::Delete(request)) => PendingEdit::Delete(request),
            None => {
                // A buffer edit with no key plan (a test reaching the buffer
                // directly). Infer from where the range sits.
                if to > from {
                    PendingEdit::Delete(DeleteRequest::new(
                        if to == cursor {
                            DeleteDirection::Before
                        } else {
                            DeleteDirection::After
                        },
                        DeleteUnit::Grapheme,
                    ))
                } else if to == cursor {
                    PendingEdit::Delete(DeleteRequest::new(
                        DeleteDirection::Before,
                        DeleteUnit::Grapheme,
                    ))
                } else if from == cursor {
                    PendingEdit::Delete(DeleteRequest::new(
                        DeleteDirection::After,
                        DeleteUnit::Grapheme,
                    ))
                } else {
                    return;
                }
            }
        };
        self.imp().pending.borrow_mut().push(edit);
        self.schedule_flush();
    }

    /// The extra ranges, last first, so earlier offsets stay valid.
    fn extras_back_to_front(&self) -> Vec<(usize, usize)> {
        let buffer = self.buffer();
        let mut ranges: Vec<(usize, usize)> = self
            .imp()
            .extras
            .borrow()
            .iter()
            .map(|extra| (extra.start(&buffer), extra.end(&buffer)))
            .collect();
        ranges.sort_by(|a, b| b.cmp(a));
        ranges
    }

    /// Delete at every extra cursor when GTK's own delete had nothing to do
    /// at the primary (Backspace at 0, Delete at the end).
    pub(crate) fn delete_at_extras(&self, request: DeleteRequest) {
        self.flush();
        let ranges = self.extras_back_to_front();
        if ranges.is_empty() {
            return;
        }
        let buffer = self.buffer();
        buffer.begin_user_action();
        REPLAYING.with(|flag| flag.set(true));
        for (start, end) in ranges {
            if end > start {
                let mut begin = buffer.iter_at_offset(start as i32);
                let mut finish = buffer.iter_at_offset(end as i32);
                buffer.delete(&mut begin, &mut finish);
            } else {
                self.delete_unit(start, request);
            }
        }
        REPLAYING.with(|flag| flag.set(false));
        buffer.end_user_action();
        self.merge_extras();
        self.queue_draw();
        crate::log_verbose!("cursors", "deleted at the extras (primary was at the edge)");
    }

    // ----- test-facing editing -------------------------------------------

    /// What a typed key becomes: GtkTextView deletes the primary selection,
    /// then inserts at the cursor, inside one user action. Calling the same
    /// buffer API gives the tests the real replay path.
    pub fn type_at_all_cursors(&self, text: &str) {
        let buffer = self.buffer();
        let replaces_selection = buffer.selection_bounds().is_some();
        self.imp().plan.set(Some(KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Insert { replaces_selection }),
        }));
        self.arm();
        if let Some((mut start, mut end)) = buffer.selection_bounds() {
            buffer.delete(&mut start, &mut end);
        }
        let mut at = buffer.iter_at_offset(buffer.cursor_position());
        buffer.insert(&mut at, text);
        self.flush();
    }

    /// GtkTextView's Backspace path, including its grapheme handling and the
    /// edge route the key controller uses.
    pub fn backspace_at_all_cursors(&self) {
        self.delete_key_at_all_cursors(DeleteRequest::new(
            DeleteDirection::Before,
            DeleteUnit::Grapheme,
        ));
    }

    /// Ctrl+Backspace: delete a word before every cursor.
    pub fn word_backspace_at_all_cursors(&self) {
        self.delete_key_at_all_cursors(DeleteRequest::new(
            DeleteDirection::Before,
            DeleteUnit::Word,
        ));
    }

    /// Delete forward at every cursor.
    pub fn delete_at_all_cursors(&self) {
        self.delete_key_at_all_cursors(DeleteRequest::new(
            DeleteDirection::After,
            DeleteUnit::Grapheme,
        ));
    }

    /// Ctrl+Delete: delete a word after every cursor.
    pub fn word_delete_at_all_cursors(&self) {
        self.delete_key_at_all_cursors(DeleteRequest::new(
            DeleteDirection::After,
            DeleteUnit::Word,
        ));
    }

    fn delete_key_at_all_cursors(&self, request: DeleteRequest) {
        let buffer = self.buffer();
        let selection = buffer.selection_bounds();
        let cursor = buffer.cursor_position();
        let at_edge = match request.direction {
            DeleteDirection::Before => selection.is_none() && cursor <= 0,
            DeleteDirection::After => selection.is_none() && cursor >= buffer.char_count(),
        };
        if self.extra_count() > 0 && at_edge {
            self.delete_at_extras(request);
            return;
        }
        self.imp().plan.set(Some(KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Delete(request)),
        }));
        self.arm();
        if let Some((mut start, mut end)) = selection {
            buffer.delete(&mut start, &mut end);
        } else if request.direction == DeleteDirection::Before {
            let mut at = buffer.iter_at_offset(cursor);
            match request.unit {
                DeleteUnit::Grapheme => {
                    at.backward_cursor_position();
                }
                DeleteUnit::Word => {
                    at.backward_word_start();
                }
            }
            let mut finish = buffer.iter_at_offset(cursor);
            if at.offset() != finish.offset() {
                buffer.delete(&mut at, &mut finish);
            }
        } else {
            let mut at = buffer.iter_at_offset(cursor);
            let mut after = at;
            match request.unit {
                DeleteUnit::Grapheme => {
                    after.forward_cursor_position();
                }
                DeleteUnit::Word => {
                    after.forward_word_end();
                }
            }
            if after.offset() != at.offset() {
                buffer.delete(&mut at, &mut after);
            }
        }
        self.flush();
    }

    /// Test and measurement helper: replace the extras with carets at
    /// `offsets`, merging as the real add path does.
    #[cfg(test)]
    pub(crate) fn set_test_cursors(&self, offsets: &[usize]) {
        self.collapse_cursors();
        for &offset in offsets {
            self.push_extra(Selection::caret(offset));
        }
        self.merge_extras();
    }

    /// Test and measurement helper: run the caret drawing code `times` times.
    /// This is `draw_inner` without the focus gate, so it measures the same
    /// rectangles GtkTextView asks for when the view is focused.
    #[cfg(test)]
    pub(crate) fn draw_carets_for_test(&self, times: u32) -> std::time::Duration {
        let snapshot = gtk::Snapshot::new();
        let start = std::time::Instant::now();
        for _ in 0..times {
            draw_inner(self, gtk::TextViewLayer::AboveText, &snapshot);
        }
        start.elapsed()
    }

    // ----- drawing --------------------------------------------------------

    fn selection_rgba(&self) -> gdk::RGBA {
        self.buffer()
            .style_scheme()
            .and_then(|scheme| scheme.style("selection"))
            .and_then(|style| style.background())
            .and_then(|background| gdk::RGBA::parse(background.as_str()).ok())
            .unwrap_or_else(|| {
                let mut color = self.color();
                color.set_alpha(0.30);
                color
            })
    }

    /// Pango's caret rectangle is what GtkTextView uses
    /// (`gtkrenderlayout.c:gtk_css_style_snapshot_caret`), so the extra caret
    /// gets the same width as the primary from the same font.
    fn caret_width(&self) -> f32 {
        let layout = self.create_pango_layout(Some("xx"));
        let (strong, _weak) = layout.caret_pos(1);
        let width = strong.width() as f64 / pango::SCALE as f64;
        width.max(1.0) as f32
    }
}

/// GtkTextView's primary selection, in character offsets.
fn primary_selection(buffer: &sourceview5::Buffer) -> Selection {
    buffer
        .selection_bounds()
        .map(|(start, end)| Selection::new(start.offset() as usize, end.offset() as usize))
        .unwrap_or_else(|| {
            let offset = buffer.cursor_position().max(0) as usize;
            Selection::caret(offset)
        })
}

/// Map a GDK key to the pure model's key. Printable keys keep their
/// character; navigation, Return, Tab and the two delete keys are named.
fn key_from_gdk(key: gdk::Key) -> Key {
    match key {
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => Key::Return,
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => Key::Tab,
        gdk::Key::BackSpace => Key::BackSpace,
        gdk::Key::Delete | gdk::Key::KP_Delete => Key::Delete,
        gdk::Key::Up | gdk::Key::KP_Up => Key::Up,
        gdk::Key::Down | gdk::Key::KP_Down => Key::Down,
        gdk::Key::Left | gdk::Key::KP_Left => Key::Left,
        gdk::Key::Right | gdk::Key::KP_Right => Key::Right,
        gdk::Key::Home | gdk::Key::KP_Home => Key::Home,
        gdk::Key::End | gdk::Key::KP_End => Key::End,
        gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Key::PageUp,
        gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Key::PageDown,
        _ => key
            .to_unicode()
            .filter(|character| !character.is_control())
            .map_or(Key::Other, Key::Character),
    }
}

fn modifiers_from_gdk(state: gdk::ModifierType) -> Modifiers {
    Modifiers {
        control: state.contains(gdk::ModifierType::CONTROL_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        super_key: state.contains(gdk::ModifierType::SUPER_MASK),
    }
}

/// The snapshot layer is translated by `-xoffset, -yoffset` before it is
/// called (`gtk-4.22.4/gtk/gtktextview.c:6177-6192`), so the rectangles below
/// are buffer coordinates and `iter_location` can be used unchanged.
fn draw(view: &GimbalView, layer: gtk::TextViewLayer, snapshot: &gtk::Snapshot) {
    if !view.has_focus() {
        return;
    }
    draw_inner(view, layer, snapshot);
}

fn draw_inner(view: &GimbalView, layer: gtk::TextViewLayer, snapshot: &gtk::Snapshot) {
    let set = view.cursor_set();
    if set.extra_count() == 0 {
        return;
    }
    let buffer = view.buffer();
    match layer {
        gtk::TextViewLayer::BelowText => {
            let color = view.selection_rgba();
            for selection in set.extras().filter(|selection| !selection.is_empty()) {
                for rect in selection_rects(view, &buffer, selection.start(), selection.end()) {
                    snapshot.append_color(&color, &rect);
                }
            }
        }
        gtk::TextViewLayer::AboveText => {
            let color = view.color();
            let width = view.caret_width();
            for selection in set.extras().filter(|selection| selection.is_empty()) {
                let iter = buffer.iter_at_offset(selection.head as i32);
                let location = view.iter_location(&iter);
                if location.height() <= 0 {
                    continue;
                }
                snapshot.append_color(
                    &color,
                    &graphene::Rect::new(
                        location.x() as f32,
                        location.y() as f32,
                        width,
                        location.height() as f32,
                    ),
                );
            }
        }
        _ => {}
    }
}

/// One rectangle per line, clipped to the line's text. A wrapped line is
/// approximated by its first visual line; the spike's cursors are carets.
fn selection_rects(
    view: &GimbalView,
    buffer: &sourceview5::Buffer,
    start: usize,
    end: usize,
) -> Vec<graphene::Rect> {
    let mut rects = Vec::new();
    let start_iter = buffer.iter_at_offset(start as i32);
    let end_iter = buffer.iter_at_offset(end as i32);
    for line in start_iter.line()..=end_iter.line() {
        let Some(line_start) = buffer.iter_at_line(line) else {
            continue;
        };
        let mut line_end = line_start;
        line_end.forward_to_line_end();
        let segment_start = start.max(line_start.offset().max(0) as usize);
        let segment_end = end.min(line_end.offset().max(0) as usize);
        if segment_end < segment_start {
            continue;
        }
        let (y, height) = view.line_yrange(&line_start);
        let x = view
            .iter_location(&buffer.iter_at_offset(segment_start as i32))
            .x() as f32;
        let right = if segment_end > segment_start {
            let last = view.iter_location(&buffer.iter_at_offset(segment_end as i32 - 1));
            (last.x() + last.width()) as f32
        } else {
            x + view.caret_width()
        };
        rects.push(graphene::Rect::new(
            x,
            y as f32,
            (right - x).max(1.0),
            height as f32,
        ));
    }
    rects
}
