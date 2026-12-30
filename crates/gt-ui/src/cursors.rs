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

    /// The text of the last block copy (M4d), app-wide so a block copied in
    /// one tab pastes as a block in another. A paste treats the clipboard as
    /// a block only while it still holds exactly this text.
    static BLOCK_CLIPBOARD: RefCell<Option<String>> = const { RefCell::new(None) };
}

use gt_core::cursors::{
    BlockGesture, BlockPoint, BlockRelease, CursorSet, DeleteDirection, DeleteRequest, DeleteUnit,
    Key, KeyAction, KeyEdit, KeyPlan, Modifiers, Selection, block_gesture, block_paste_plan,
    block_point_at, block_point_offset, block_release, block_selections, completion_span,
    copy_rows, copy_text, find_matches, line_count, line_end_column, line_indent, nearest_offset,
    next_match, passed_drag_threshold, paste_pieces, selections_conflict, widest_line_end, word_at,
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
    /// Up/Down's goal x in buffer coordinates, kept across short lines as
    /// GtkTextView keeps the primary's virtual cursor x. Any other movement
    /// or edit clears it.
    goal_x: Cell<Option<i32>>,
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

/// A Shift+Alt or middle-button press in progress (M4d): a click until the
/// pointer passes GTK's drag threshold, a block after.
#[derive(Clone, Copy, Debug)]
pub struct BlockDrag {
    gesture: BlockGesture,
    /// The press point in widget coordinates.
    x: f64,
    y: f64,
    /// The block's anchor, once the drag has started.
    anchor: Option<BlockPoint>,
}

/// One buffered primary edit, waiting for the idle that replays it.
pub enum PendingEdit {
    Insert(String),
    Delete(DeleteRequest),
    /// Return (M4e): a newline, then the extra's own line's indent.
    Newline,
    /// A delete that ended at the primary while an insert key was handled:
    /// a word completion replacing what was typed. At an extra, the same text
    /// before the caret is deleted only when it is there.
    DeleteBeforeText(String),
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
        /// Shift+Alt+Up/Down's goal display column for the current run.
        pub line_goal: Cell<Option<usize>>,
        /// The range Ctrl+D selected as a word, so later presses match whole
        /// words only while the primary is still exactly that word.
        pub word_session: Cell<Option<(usize, usize)>>,
        /// Called whenever the extras change (the status bar's count).
        pub on_change: RefCell<Option<Box<dyn Fn()>>>,
        /// Block mode (Ctrl+Shift+B): Shift+arrows grow a block (M4d).
        pub block_mode: Cell<bool>,
        /// The current block's corners, while the cursors are one. The head
        /// keeps its column even on a short line, so it restores the width
        /// when it moves back onto a long one.
        pub block: Cell<Option<(BlockPoint, BlockPoint)>>,
        /// A Shift+Alt or middle press in progress.
        pub drag: Cell<Option<BlockDrag>>,
        /// Whether extra cursors are allowed now (Vim mode says no). The
        /// window sets it; without it they are allowed.
        pub cursors_allowed: RefCell<Option<Box<dyn Fn() -> bool>>>,
        /// The document's buffer and what this view listens for on it. The
        /// buffer outlives the view while another view shows the document.
        pub buffer: glib::WeakRef<gtk::TextBuffer>,
        pub on_buffer: RefCell<Vec<glib::SignalHandlerId>>,
        /// Tests copy and paste through the real signals into this slot, so a
        /// test run never touches the desktop's clipboard (the UI tests run
        /// on whatever display the shell has).
        #[cfg(test)]
        pub test_clipboard: RefCell<Option<String>>,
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

        fn dispose(&self) {
            // Hover, signature help, Go to Line and the code menus hang on
            // the view, and GTK's own dispose never gets past them (see
            // `popover.rs`).
            crate::popover::take_down_all(&*self.obj());
            if let Some(buffer) = self.buffer.upgrade() {
                for handler in self.on_buffer.take() {
                    buffer.disconnect(handler);
                }
                for extra in self.extras.take() {
                    buffer.delete_mark(&extra.anchor);
                    buffer.delete_mark(&extra.head);
                }
            }
        }
    }

    impl WidgetImpl for GimbalView {}

    impl TextViewImpl for GimbalView {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            super::draw(self.obj().upcast_ref(), layer, &snapshot);
        }
    }

    impl ViewImpl for GimbalView {
        /// M4e: a snippet expands at the primary only. Every expansion goes
        /// through this vfunc (a trigger + Tab, or a completion's snippet),
        /// so the extras collapse first; snippet placeholders at several
        /// cursors are out of scope.
        fn push_snippet(&self, snippet: &sourceview5::Snippet, location: &gtk::TextIter) {
            let view = self.obj();
            if view.extra_count() > 0 {
                crate::log!(
                    "cursors",
                    "a snippet expands at the primary only; collapsing"
                );
                view.collapse_cursors();
            }
            self.parent_push_snippet(snippet, location);
        }

        /// GtkSourceView's Alt+Up/Down move the primary's lines only, so the
        /// extras collapse first (Mango takes these keys anyway).
        fn move_lines(&self, down: bool) {
            self.obj().collapse_cursors();
            self.parent_move_lines(down);
        }

        fn move_words(&self, steps: i32) {
            self.obj().collapse_cursors();
            self.parent_move_words(steps);
        }
    }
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
        let insert = buffer.connect_insert_text(move |buffer, location, text| {
            let Some(view) = weak.upgrade() else {
                return;
            };
            view.record_insert(buffer, location, text);
        });
        let weak = self.downgrade();
        let delete = buffer.connect_delete_range(move |buffer, start, end| {
            let Some(view) = weak.upgrade() else {
                return;
            };
            view.record_delete(buffer, start, end);
        });
        let weak = self.downgrade();
        let undo = buffer.connect_undo(move |_| {
            if let Some(view) = weak.upgrade() {
                view.collapse_cursors();
            }
        });
        let weak = self.downgrade();
        let redo = buffer.connect_redo(move |_| {
            if let Some(view) = weak.upgrade() {
                view.collapse_cursors();
            }
        });
        self.imp().buffer.set(Some(buffer.upcast_ref()));
        self.imp()
            .on_buffer
            .replace(vec![insert, delete, undo, redo]);

        // M4c: every movement key reaches GtkTextView's `move-cursor`
        // keybinding signal (`gtk-4.22.4/gtk/gtktextview.c:1262`), with Shift
        // as `extend_selection`. The handler below runs before the class
        // handler (the signal is RUN_LAST), so it moves the extras from the
        // same step GTK is about to apply to the primary; the `after` handler
        // merges once the primary has moved too.
        let weak = self.downgrade();
        self.connect_move_cursor(move |this, step, count, extend| {
            if let Some(view) = weak.upgrade()
                && view.move_extras(step, count, extend)
            {
                // The block took the step itself and already placed the
                // primary; GTK must not extend it as well.
                this.stop_signal_emission_by_name("move-cursor");
            }
        });
        let weak = self.downgrade();
        self.connect_local("move-cursor", true, move |_| {
            if let Some(view) = weak.upgrade() {
                view.after_movement();
            }
            None
        });

        // Copy, cut and paste with extras (M4c). Each handler stops the
        // default only when it did the work itself.
        let weak = self.downgrade();
        self.connect_copy_clipboard(move |this| {
            if weak
                .upgrade()
                .is_some_and(|view| view.copy_selections(false))
            {
                this.stop_signal_emission_by_name("copy-clipboard");
            }
        });
        let weak = self.downgrade();
        self.connect_cut_clipboard(move |this| {
            if weak
                .upgrade()
                .is_some_and(|view| view.copy_selections(true))
            {
                this.stop_signal_emission_by_name("cut-clipboard");
            }
        });
        let weak = self.downgrade();
        self.connect_paste_clipboard(move |this| {
            if weak
                .upgrade()
                .is_some_and(|view| view.paste_at_all_cursors())
            {
                this.stop_signal_emission_by_name("paste-clipboard");
            }
        });

        // Shift+Alt and the middle button (M4d): claim the press before
        // GtkTextView sees it (it would extend the selection, or paste the
        // primary selection on press, `gtktextview.c:5864-5874`), then decide
        // click or drag at GTK's drag threshold.
        let drag = gtk::GestureDrag::new();
        drag.set_button(0);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.downgrade();
        drag.connect_drag_begin(move |gesture, x, y| {
            let Some(view) = weak.upgrade() else {
                return;
            };
            let modifiers = modifiers_from_gdk(gesture.current_event_state());
            let Some(kind) = block_gesture(gesture.current_button(), modifiers) else {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            if !view.cursors_allowed() {
                // Vim mode: GtkTextView keeps its own Shift+click and
                // middle-click paste.
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            view.imp().drag.set(Some(BlockDrag {
                gesture: kind,
                x,
                y,
                anchor: None,
            }));
        });
        let weak = self.downgrade();
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(view) = weak.upgrade() {
                view.drag_moved(dx, dy);
            }
        });
        let weak = self.downgrade();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(view) = weak.upgrade() {
                view.drag_released();
            }
        });
        self.add_controller(drag);

        // The key controller only carries out the pure plan. Backspace at
        // offset 0 and Delete at the end have no primary buffer edit to
        // replay, so they are handled here. Shortcuts (Ctrl+Z, Ctrl+S, ...)
        // do not arm, because GtkTextHistory disables undo while a user
        // action is open.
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
        let extras: Vec<Selection> = self
            .imp()
            .extras
            .borrow()
            .iter()
            .map(|extra| extra.selection(&buffer))
            .collect();
        CursorSet::with_extras(primary_selection(&buffer), extras)
    }

    /// All cursors, the primary included, from the marks alone: no sort and
    /// no merge. The marks are merged after every add, move and edit, so
    /// this is the count the status bar shows; GTK notifies the cursor
    /// position on every replayed insert, so it has to be cheap.
    pub fn cursor_count(&self) -> usize {
        self.imp().extras.borrow().len() + 1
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
        // M4c: the run keeps the column it started at, so a short line in
        // between does not pull every later cursor to its end.
        let goal = if set.extra_count() == 0 {
            None
        } else {
            self.imp().line_goal.get()
        };
        let Some((selection, column)) = set.line_caret_at(&text, width, down, goal) else {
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
        self.imp().line_goal.set(Some(column));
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
        // A caret exactly there, or (M4c) a selection extra that contains the
        // offset, is removed.
        let found =
            {
                let buffer = self.buffer();
                self.imp().extras.borrow().iter().position(|extra| {
                    extra.start(&buffer) <= offset && offset <= extra.end(&buffer)
                })
            };
        if let Some(index) = found {
            let extra = self.imp().extras.borrow_mut().remove(index);
            let buffer = self.buffer();
            buffer.delete_mark(&extra.anchor);
            buffer.delete_mark(&extra.head);
            self.queue_draw();
            self.changed();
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
        self.imp().line_goal.set(None);
        self.imp().block.set(None);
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
        self.changed();
        crate::log!(
            "cursors",
            "collapsed to the primary ({} removed)",
            extras.len()
        );
    }

    /// Ctrl+U (M4c): drop the most recently added extra. The extras are kept
    /// in the order they were added, and merging keeps that order.
    pub fn remove_last_cursor(&self) -> bool {
        let Some(extra) = self.imp().extras.borrow_mut().pop() else {
            crate::log!("cursors", "no extra cursor to remove");
            return false;
        };
        let buffer = self.buffer();
        let offset = extra.head_offset(&buffer);
        buffer.delete_mark(&extra.anchor);
        buffer.delete_mark(&extra.head);
        self.queue_draw();
        self.changed();
        crate::log!(
            "cursors",
            "removed the last added cursor at offset {offset} ({} extras)",
            self.extra_count()
        );
        true
    }

    /// After GtkTextView's menu pops up (M4e): with extras, Copy follows any
    /// cursor's selection, not just the primary's, and Cut too when the view
    /// is editable. Returns whether it enabled anything.
    pub fn enable_clipboard_actions_for_extras(&self) -> bool {
        if self.imp().extras.borrow().is_empty() {
            return false;
        }
        let any = self
            .cursor_set()
            .selections()
            .iter()
            .any(|selection| !selection.is_empty());
        if !any {
            return false;
        }
        self.action_set_enabled("clipboard.copy", true);
        if self.is_editable() {
            self.action_set_enabled("clipboard.cut", true);
        }
        true
    }

    /// The status bar's hook: called whenever the extras change.
    pub fn set_on_change(&self, callback: impl Fn() + 'static) {
        *self.imp().on_change.borrow_mut() = Some(Box::new(callback));
    }

    fn changed(&self) {
        if let Some(callback) = self.imp().on_change.borrow().as_ref() {
            callback();
        }
    }

    fn push_extra(&self, selection: Selection) {
        self.push_extras(&[selection]);
    }

    /// Add several extras with one merge at the end, so Ctrl+Shift+L's
    /// thousands of matches cost one pass rather than one each.
    fn push_extras(&self, selections: &[Selection]) {
        let buffer = self.buffer();
        {
            let mut extras = self.imp().extras.borrow_mut();
            for selection in selections {
                let anchor = buffer.create_mark(
                    None,
                    &buffer.iter_at_offset(selection.anchor as i32),
                    false,
                );
                let head =
                    buffer.create_mark(None, &buffer.iter_at_offset(selection.head as i32), false);
                extras.push(Extra {
                    anchor,
                    head,
                    goal_x: Cell::new(None),
                });
            }
        }
        self.merge_extras();
        self.queue_draw();
        self.changed();
    }

    /// Drop the marks of any extra that now coincides with, or overlaps, the
    /// primary or an earlier extra. The pure `CursorSet` already merges for
    /// counting; this keeps the raw marks honest so a replay never happens
    /// twice at one offset.
    ///
    /// M4c: one sort and one sweep instead of comparing every pair, and the
    /// shared `selections_conflict` rule, so two selections that only touch
    /// (adjacent Ctrl+Shift+L matches) stay separate. The kept extras keep
    /// the order they were added in (Ctrl+U removes the last).
    fn merge_extras(&self) {
        let buffer = self.buffer();
        let primary = primary_selection(&buffer);
        let extras = std::mem::take(&mut *self.imp().extras.borrow_mut());
        if extras.is_empty() {
            return;
        }
        let selections: Vec<Selection> = extras
            .iter()
            .map(|extra| extra.selection(&buffer))
            .collect();
        let mut keep: Vec<bool> = selections
            .iter()
            .map(|selection| !selections_conflict(*selection, primary))
            .collect();
        let mut order: Vec<usize> = (0..selections.len()).filter(|index| keep[*index]).collect();
        // Earlier-added extras win a tie, so a merge never drops the older one.
        order.sort_by_key(|index| (selections[*index].start(), selections[*index].end(), *index));
        let mut last: Option<Selection> = None;
        for index in order {
            let selection = selections[index];
            if last.is_some_and(|previous| selections_conflict(previous, selection)) {
                keep[index] = false;
            } else {
                last = Some(match last {
                    Some(previous) if previous.end() > selection.end() => previous,
                    _ => selection,
                });
            }
        }
        let mut kept = Vec::with_capacity(extras.len());
        let mut removed = 0;
        for (extra, keep) in extras.into_iter().zip(keep) {
            if keep {
                kept.push(extra);
            } else {
                buffer.delete_mark(&extra.anchor);
                buffer.delete_mark(&extra.head);
                removed += 1;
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
            self.changed();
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
            // An edit changes columns, so the goals no longer mean anything,
            // and a block is a set of ordinary cursors from now on.
            self.clear_goals();
            self.imp().block.set(None);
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
            PendingEdit::Newline => {
                if end > start {
                    let mut begin = buffer.iter_at_offset(start as i32);
                    let mut finish = buffer.iter_at_offset(end as i32);
                    buffer.delete(&mut begin, &mut finish);
                }
                // The indent comes from this extra's own line, as
                // GtkSourceView's default indenter does for the primary.
                let indent = if self.is_auto_indent() {
                    line_indent(&self.full_text(), start)
                } else {
                    String::new()
                };
                let mut at = buffer.iter_at_offset(start as i32);
                buffer.insert(&mut at, &format!("\n{indent}"));
            }
            PendingEdit::DeleteBeforeText(typed) => {
                if end > start {
                    let mut begin = buffer.iter_at_offset(start as i32);
                    let mut finish = buffer.iter_at_offset(end as i32);
                    buffer.delete(&mut begin, &mut finish);
                    return;
                }
                let length = typed.chars().count();
                if start < length {
                    return;
                }
                let mut begin = buffer.iter_at_offset((start - length) as i32);
                let mut finish = buffer.iter_at_offset(start as i32);
                if buffer.text(&begin, &finish, true).as_str() == typed {
                    buffer.delete(&mut begin, &mut finish);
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
            edit: Some(KeyEdit::Insert { newline, .. }),
            ..
        }) = self.imp().plan.get()
        else {
            return;
        };
        // A user edit at the primary: the insert mark is where the text goes.
        if buffer.cursor_position() != location.offset() {
            return;
        }
        let blank = |text: &str| {
            text.chars()
                .all(|character| character == ' ' || character == '\t')
        };
        let edit = if newline && text.starts_with('\n') && blank(&text[1..]) {
            // GtkSourceView's Return: the newline, perhaps with the primary
            // line's indent in the same insert. Each extra takes its own.
            PendingEdit::Newline
        } else if newline
            && blank(text)
            && matches!(
                self.imp().pending.borrow().last(),
                Some(PendingEdit::Newline)
            )
        {
            // The indenter's separate insert after the newline: the extras
            // already get their own indent from `Newline`.
            return;
        } else {
            PendingEdit::Insert(text.to_string())
        };
        self.imp().pending.borrow_mut().push(edit);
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
                ..
            }) => return,
            // Overwrite mode deletes the character after the cursor, then
            // inserts; a word completion accepted with Return or Tab deletes
            // what was typed before it (M4e), which only goes at an extra
            // with the same text before it.
            Some(KeyEdit::Insert {
                replaces_selection: false,
                ..
            }) => {
                if from == cursor {
                    PendingEdit::Delete(DeleteRequest::new(
                        DeleteDirection::After,
                        DeleteUnit::Grapheme,
                    ))
                } else if to == cursor {
                    PendingEdit::DeleteBeforeText(buffer.text(start, end, true).to_string())
                } else {
                    return;
                }
            }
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
        // A read-only view (a /nix/store file, say) must not change. GTK
        // refuses its own edit at the primary, but this path writes the
        // buffer directly, so it checks for itself.
        if !self.is_editable() {
            crate::log_verbose!("cursors", "read-only view: nothing deleted at the extras");
            return;
        }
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

    // ----- M4c: movement ---------------------------------------------------

    /// GtkTextView's `move-cursor`, before the class handler moves the
    /// primary: apply the same step at every extra, the way
    /// `gtk_text_view_move_cursor` applies it to the insert mark
    /// (`gtk-4.22.4/gtk/gtktextview.c:6602-6830`). Pages, horizontal pages
    /// and the buffer ends collapse to the primary first (VS Code); GTK then
    /// moves the primary alone.
    fn move_extras(&self, step: gtk::MovementStep, count: i32, extend: bool) -> bool {
        // M4d: in block mode, Shift+movement grows the block (or starts one
        // at a lone primary). With free cursors and no block, each cursor
        // extends on its own, as in M4c.
        if extend
            && count != 0
            && self.imp().block_mode.get()
            && (self.imp().block.get().is_some() || self.imp().extras.borrow().is_empty())
        {
            self.grow_block(step, count);
            return true;
        }
        if !extend {
            // Plain movement: a block becomes ordinary cursors, which move.
            self.imp().block.set(None);
        }
        if self.imp().extras.borrow().is_empty() || count == 0 {
            return false;
        }
        self.imp().line_goal.set(None);
        if matches!(
            step,
            gtk::MovementStep::Pages
                | gtk::MovementStep::HorizontalPages
                | gtk::MovementStep::BufferEnds
        ) {
            crate::log_verbose!("cursors", "{step:?} collapses to the primary");
            self.collapse_cursors();
            return false;
        }
        let buffer = self.buffer();
        let extras = self.imp().extras.borrow();
        for extra in extras.iter() {
            let anchor = extra.anchor_offset(&buffer);
            let head = extra.head_offset(&buffer);
            // Without Shift, a selection first collapses to its end in the
            // direction of travel; the plain position steps stop there.
            let cancel = !extend && anchor != head;
            let base = if cancel {
                if count > 0 {
                    anchor.max(head)
                } else {
                    anchor.min(head)
                }
            } else {
                head
            };
            let mut iter = buffer.iter_at_offset(base as i32);
            if step == gtk::MovementStep::DisplayLines {
                let goal = extra
                    .goal_x
                    .get()
                    .unwrap_or_else(|| self.iter_location(&iter).x());
                self.move_by_display_lines(&mut iter, count, Some(goal));
                extra.goal_x.set(Some(goal));
            } else {
                self.step_iter(&mut iter, step, count, cancel);
                extra.goal_x.set(None);
            }
            buffer.move_mark(&extra.head, &iter);
            if !extend {
                buffer.move_mark(&extra.anchor, &iter);
            }
        }
        drop(extras);
        self.queue_draw();
        false
    }

    /// One `move-cursor` step for a non-vertical movement, copied from
    /// `gtk_text_view_move_cursor`.
    fn step_iter(
        &self,
        iter: &mut gtk::TextIter,
        step: gtk::MovementStep,
        count: i32,
        cancel: bool,
    ) {
        match step {
            // A cancelled selection stops at its end: no further step.
            gtk::MovementStep::LogicalPositions if !cancel => {
                iter.forward_visible_cursor_positions(count);
            }
            gtk::MovementStep::VisualPositions if !cancel => {
                self.move_visually(iter, count);
            }
            gtk::MovementStep::Words => {
                if count < 0 {
                    if !iter.backward_visible_word_starts(-count) {
                        iter.set_line_offset(0);
                    }
                } else if !iter.forward_visible_word_ends(count) {
                    iter.forward_to_line_end();
                }
            }
            gtk::MovementStep::DisplayLineEnds => {
                let mut count = count;
                if count > 1 {
                    count -= 1;
                    self.move_by_display_lines(iter, count, None);
                    count = 1;
                } else if count < -1 {
                    count += 1;
                    self.move_by_display_lines(iter, count, None);
                    count = -1;
                }
                if count > 0 {
                    self.forward_display_line_end(iter);
                } else if count < 0 {
                    self.backward_display_line_start(iter);
                }
            }
            gtk::MovementStep::Paragraphs => {
                let mut count = count;
                if count > 0 {
                    if !iter.ends_line() {
                        iter.forward_to_line_end();
                        count -= 1;
                    }
                    iter.forward_visible_lines(count);
                    iter.forward_to_line_end();
                } else {
                    if iter.line_offset() > 0 {
                        iter.set_line_offset(0);
                    }
                    iter.forward_visible_lines(count);
                    iter.set_line_offset(0);
                }
            }
            gtk::MovementStep::ParagraphEnds => {
                if count > 0 {
                    if !iter.ends_line() {
                        iter.forward_to_line_end();
                    }
                } else {
                    iter.set_line_offset(0);
                }
            }
            _ => {}
        }
    }

    /// `gtk_text_view_move_iter_by_lines`, then (with a goal) GTK's
    /// `gtk_text_layout_move_iter_to_x`. The display-line calls are the same
    /// layout functions GTK uses (`gtktextview.c:10163-10258`). When the
    /// iterator cannot move at all, Up goes to the line's start and Down to
    /// its end, as GTK does for the primary.
    fn move_by_display_lines(&self, iter: &mut gtk::TextIter, count: i32, goal_x: Option<i32>) {
        let origin = iter.offset();
        for _ in 0..count.unsigned_abs() {
            if count > 0 {
                self.forward_display_line(iter);
            } else {
                self.backward_display_line(iter);
            }
        }
        if iter.offset() == origin {
            if count < 0 {
                iter.set_line_offset(0);
            } else {
                iter.forward_to_line_end();
            }
            return;
        }
        if let Some(x) = goal_x {
            self.move_iter_to_x(iter, x);
        }
    }

    /// Put `iter` at buffer x `x` on its own display line, the job GTK's
    /// private `gtk_text_layout_move_iter_to_x` does for the primary.
    ///
    /// Only x positions are asked for: the layout works out a line's x
    /// positions on demand, but a line it has not measured yet reports y 0,
    /// so a lookup by (x, y) can land on the wrong line (seen in the UI
    /// tests). Along one display line x only grows (left-to-right text), so a
    /// binary search over its offsets finds the position nearest `x`. Past
    /// the line's text it stops at the display line's end: Kyle's "stop at
    /// line ends" rule.
    fn move_iter_to_x(&self, iter: &mut gtk::TextIter, x: i32) {
        let mut line_start = *iter;
        if !self.starts_display_line(&line_start) {
            self.backward_display_line_start(&mut line_start);
        }
        let mut line_end = line_start;
        if !line_end.ends_line() {
            self.forward_display_line_end(&mut line_end);
        }
        let buffer = self.buffer();
        let x_at = |offset: i32| self.iter_location(&buffer.iter_at_offset(offset)).x();
        let (mut low, mut high) = (line_start.offset(), line_end.offset());
        if x_at(high) <= x {
            *iter = line_end;
            return;
        }
        // The first offset whose x is at or past the goal.
        while low < high {
            let middle = low + (high - low) / 2;
            if x_at(middle) < x {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let mut chosen = low;
        if chosen > line_start.offset() && (x - x_at(chosen - 1)) < (x_at(chosen) - x) {
            chosen -= 1;
        }
        let mut found = buffer.iter_at_offset(chosen);
        if !found.is_cursor_position() {
            found.backward_cursor_position();
        }
        *iter = found;
    }

    /// The `after` half of `move-cursor`: the primary has moved now, so
    /// cursors that met merge.
    fn after_movement(&self) {
        if self.imp().extras.borrow().is_empty() {
            return;
        }
        self.merge_extras();
        self.queue_draw();
        self.changed();
    }

    /// Forget every goal column: after an edit or a non-vertical move.
    fn clear_goals(&self) {
        self.imp().line_goal.set(None);
        for extra in self.imp().extras.borrow().iter() {
            extra.goal_x.set(None);
        }
    }

    // ----- M4d: block selection --------------------------------------------

    fn cursors_allowed(&self) -> bool {
        self.imp()
            .cursors_allowed
            .borrow()
            .as_ref()
            .is_none_or(|allowed| allowed())
    }

    /// The window's Vim check.
    pub fn set_cursors_allowed(&self, allowed: impl Fn() -> bool + 'static) {
        *self.imp().cursors_allowed.borrow_mut() = Some(Box::new(allowed));
    }

    /// Ctrl+Shift+B. Turning it off keeps the cursors as they are.
    pub fn toggle_block_mode(&self) -> bool {
        let on = !self.imp().block_mode.get();
        self.imp().block_mode.set(on);
        if !on {
            self.imp().block.set(None);
        }
        self.changed();
        crate::log!("cursors", "block mode {}", if on { "on" } else { "off" });
        on
    }

    pub fn block_mode(&self) -> bool {
        self.imp().block_mode.get()
    }

    /// For the status bar: `None` with block mode off and no block;
    /// `Some(None)` in block mode with no block yet; `Some(Some((rows,
    /// columns)))` while a block exists.
    pub fn block_summary(&self) -> Option<Option<(usize, usize)>> {
        let block = self.imp().block.get().map(|(anchor, head)| {
            (
                anchor.line.abs_diff(head.line) + 1,
                anchor.column.abs_diff(head.column),
            )
        });
        if block.is_some() || self.imp().block_mode.get() {
            Some(block)
        } else {
            None
        }
    }

    /// Make the cursors the block between `anchor` and `head`: the head's row
    /// is the primary, the other rows are the extras.
    pub fn set_block(&self, anchor: BlockPoint, head: BlockPoint) {
        self.flush();
        let text = self.full_text();
        let tab_width = self.tab_width().max(1) as usize;
        let (rows, primary) = block_selections(&text, anchor, head, tab_width);
        let buffer = self.buffer();
        let head_row = rows[primary];
        buffer.select_range(
            &buffer.iter_at_offset(head_row.head as i32),
            &buffer.iter_at_offset(head_row.anchor as i32),
        );
        let others: Vec<Selection> = rows
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != primary)
            .map(|(_, row)| *row)
            .collect();
        self.set_extras(&others);
        self.imp().block.set(Some((anchor, head)));
        self.imp().line_goal.set(None);
        self.queue_draw();
        self.changed();
    }

    /// Replace the extras with `selections`, moving the marks that exist and
    /// creating or deleting only the difference, so a block growing a row
    /// at a time does not recreate a thousand marks per step.
    fn set_extras(&self, selections: &[Selection]) {
        let buffer = self.buffer();
        {
            let mut extras = self.imp().extras.borrow_mut();
            while extras.len() > selections.len() {
                if let Some(extra) = extras.pop() {
                    buffer.delete_mark(&extra.anchor);
                    buffer.delete_mark(&extra.head);
                }
            }
            for (index, selection) in selections.iter().enumerate() {
                let anchor = buffer.iter_at_offset(selection.anchor as i32);
                let head = buffer.iter_at_offset(selection.head as i32);
                if let Some(extra) = extras.get(index) {
                    buffer.move_mark(&extra.anchor, &anchor);
                    buffer.move_mark(&extra.head, &head);
                    extra.goal_x.set(None);
                } else {
                    extras.push(Extra {
                        anchor: buffer.create_mark(None, &anchor, false),
                        head: buffer.create_mark(None, &head, false),
                        goal_x: Cell::new(None),
                    });
                }
            }
        }
        self.merge_extras();
    }

    /// Shift+movement in block mode: move the block's head by the step GTK
    /// would have applied, then rebuild the rows. Left/Right move a column;
    /// Up/Down (and Ctrl+Up/Down) a line; Home/End to column 0 or the head
    /// line's end; PageUp/Down a screen of lines; Ctrl+Home/End the first or
    /// last line. The column stops at the widest line end in the block.
    fn grow_block(&self, step: gtk::MovementStep, count: i32) {
        let started = std::time::Instant::now();
        let buffer = self.buffer();
        let text = self.full_text();
        let tab_width = self.tab_width().max(1) as usize;
        let (anchor, mut head) = self.imp().block.get().unwrap_or_else(|| {
            let point = block_point_at(&text, buffer.cursor_position().max(0) as usize, tab_width);
            (point, point)
        });
        let last_line = line_count(&text) - 1;
        let shift_line =
            |line: usize, by: i64| (line as i64 + by).clamp(0, last_line as i64) as usize;
        match step {
            gtk::MovementStep::LogicalPositions | gtk::MovementStep::VisualPositions => {
                head.column = (head.column as i64 + i64::from(count)).max(0) as usize;
            }
            gtk::MovementStep::Words => {
                let mut iter =
                    buffer.iter_at_offset(block_point_offset(&text, head, tab_width) as i32);
                if count > 0 {
                    iter.forward_visible_word_ends(count);
                } else {
                    iter.backward_visible_word_starts(-count);
                }
                head.column = if iter.line() as usize == head.line {
                    block_point_at(&text, iter.offset().max(0) as usize, tab_width).column
                } else if count > 0 {
                    line_end_column(&text, head.line, tab_width).unwrap_or(0)
                } else {
                    0
                };
            }
            gtk::MovementStep::DisplayLines | gtk::MovementStep::Paragraphs => {
                head.line = shift_line(head.line, i64::from(count));
            }
            gtk::MovementStep::DisplayLineEnds | gtk::MovementStep::ParagraphEnds => {
                head.column = if count < 0 {
                    0
                } else {
                    line_end_column(&text, head.line, tab_width).unwrap_or(0)
                };
            }
            gtk::MovementStep::Pages => {
                let rect = self.visible_rect();
                let (top, _) = self.line_at_y(rect.y());
                let (bottom, _) = self.line_at_y(rect.y() + rect.height());
                let page = (bottom.line() - top.line()).max(1);
                head.line = shift_line(head.line, i64::from(count) * i64::from(page));
            }
            gtk::MovementStep::BufferEnds => {
                head.line = if count < 0 { 0 } else { last_line };
            }
            _ => return,
        }
        let widest = widest_line_end(
            &text,
            anchor.line.min(head.line),
            anchor.line.max(head.line),
            tab_width,
        );
        head.column = head.column.min(widest.max(anchor.column));
        self.set_block(anchor, head);
        self.scroll_mark_onscreen(&buffer.get_insert());
        crate::log_verbose!(
            "cursors",
            "block {}:{} to {}:{} in {:?}",
            anchor.line + 1,
            anchor.column + 1,
            head.line + 1,
            head.column + 1,
            started.elapsed()
        );
    }

    /// The block corner under a widget point: its line (the last line below
    /// the text) and the display column the x falls in, counted in cells of
    /// the view's font, so it can lie past a short line's end and the block
    /// keeps its width.
    fn block_point_at_widget(&self, x: f64, y: f64) -> BlockPoint {
        let (x, y) = self.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let (line_start, _) = self.line_at_y(y.max(0));
        let line = line_start.line().max(0) as usize;
        let start_x = self.iter_location(&line_start).x();
        let (cell, _) = self.create_pango_layout(Some("x")).pixel_size();
        let column = if x <= start_x {
            0
        } else {
            (f64::from(x - start_x) / f64::from(cell.max(1))).round() as usize
        };
        BlockPoint::new(line, column)
    }

    fn drag_threshold(&self) -> i32 {
        gtk::Settings::default().map_or(8, |settings| settings.gtk_dnd_drag_threshold())
    }

    fn drag_moved(&self, dx: f64, dy: f64) {
        let Some(mut drag) = self.imp().drag.get() else {
            return;
        };
        if drag.anchor.is_none() {
            if !passed_drag_threshold(dx, dy, self.drag_threshold()) {
                return;
            }
            self.collapse_cursors();
            drag.anchor = Some(self.block_point_at_widget(drag.x, drag.y));
            crate::log!("cursors", "a {:?} drag started a block", drag.gesture);
        }
        let Some(anchor) = drag.anchor else {
            return;
        };
        self.imp().drag.set(Some(drag));
        let head = self.block_point_at_widget(drag.x + dx, drag.y + dy);
        self.set_block(anchor, head);
        self.scroll_mark_onscreen(&self.buffer().get_insert());
    }

    fn drag_released(&self) {
        let Some(drag) = self.imp().drag.take() else {
            return;
        };
        let (x, y) =
            self.window_to_buffer_coords(gtk::TextWindowType::Widget, drag.x as i32, drag.y as i32);
        match block_release(drag.gesture, drag.anchor.is_some()) {
            BlockRelease::ToggleCursor => {
                let offset = self.nearest_click_offset(x, y);
                self.toggle_cursor_at(offset);
            }
            BlockRelease::PastePrimary => self.paste_primary_at(self.nearest_click_offset(x, y)),
            BlockRelease::EndBlock => {
                if let Some((anchor, head)) = self.imp().block.get() {
                    crate::log!(
                        "cursors",
                        "dragged a block {}:{} to {}:{} ({} cursors)",
                        anchor.line + 1,
                        anchor.column + 1,
                        head.line + 1,
                        head.column + 1,
                        self.cursor_count()
                    );
                }
            }
        }
    }

    /// A middle click without a drag: what GtkTextView does on the press
    /// (`gtktextview.c:5864-5874`), done on the release instead, so the
    /// press can still become a block drag. It follows
    /// `gtk-enable-primary-paste`.
    fn paste_primary_at(&self, offset: usize) {
        let enabled =
            gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_primary_paste());
        if !enabled {
            crate::log!(
                "cursors",
                "middle click: primary paste is off (gtk-enable-primary-paste)"
            );
            return;
        }
        self.collapse_cursors();
        let buffer = self.buffer();
        let at = buffer.iter_at_offset(offset as i32);
        buffer.paste_clipboard(&self.primary_clipboard(), Some(&at), self.is_editable());
        crate::log!(
            "cursors",
            "middle click pasted the primary selection at offset {offset}"
        );
    }

    // ----- M4e: the rest of the editor -------------------------------------

    /// Run `edit` with the replay recorder off, then forget anything it
    /// queued: for an edit the caller applies at the extras itself (an
    /// accepted completion), or one that must not reach them.
    pub fn without_replay<R>(&self, edit: impl FnOnce() -> R) -> R {
        self.flush();
        let was = REPLAYING.with(|flag| flag.replace(true));
        let result = edit();
        REPLAYING.with(|flag| flag.set(was));
        self.imp().pending.borrow_mut().clear();
        result
    }

    /// An accepted completion at every extra (M4e): the same typed `prefix`
    /// before the cursor and `suffix` after it as at the primary are
    /// replaced by `text`, where they are there; elsewhere `text` is
    /// inserted at the cursor. Called inside the primary's user action, so
    /// it is the same undo step.
    pub fn apply_completion_at_extras(&self, prefix: &str, suffix: &str, text: &str) {
        if self.imp().extras.borrow().is_empty() || !self.is_editable() {
            return;
        }
        let buffer = self.buffer();
        let was = REPLAYING.with(|flag| flag.replace(true));
        let mut unmatched = 0;
        for (start, end) in self.extras_back_to_front() {
            let current = self.full_text();
            let (from, to) = if end > start {
                (start, end)
            } else {
                let (from, to, matched) = completion_span(&current, start, prefix, suffix);
                if !matched {
                    unmatched += 1;
                }
                (from, to)
            };
            let mut begin = buffer.iter_at_offset(from as i32);
            let mut finish = buffer.iter_at_offset(to as i32);
            buffer.delete(&mut begin, &mut finish);
            let mut at = buffer.iter_at_offset(from as i32);
            buffer.insert(&mut at, text);
        }
        REPLAYING.with(|flag| flag.set(was));
        self.clear_goals();
        self.imp().block.set(None);
        self.merge_extras();
        self.queue_draw();
        crate::log!(
            "cursors",
            "completion {text:?} at {} extras ({unmatched} without the typed prefix)",
            self.cursor_count() - 1
        );
    }

    /// After an edit the language server or a search made to the buffer
    /// (M4e): the marks have moved with it; merge the cursors that met.
    pub fn after_external_edit(&self) {
        if self.imp().extras.borrow().is_empty() {
            return;
        }
        self.clear_goals();
        self.imp().block.set(None);
        self.merge_extras();
        self.queue_draw();
        self.changed();
    }

    /// Make `primary` the buffer's selection and `extras` the extra cursors,
    /// as Find's select-all does.
    pub fn set_selections(&self, primary: Selection, extras: &[Selection]) {
        self.flush();
        let buffer = self.buffer();
        buffer.select_range(
            &buffer.iter_at_offset(primary.head as i32),
            &buffer.iter_at_offset(primary.anchor as i32),
        );
        self.imp().block.set(None);
        self.set_extras(extras);
        self.queue_draw();
        self.changed();
    }

    /// Tests: GtkSourceView's Return, as the key handler does it: a newline,
    /// then the indenter's copy of the primary line's indent as a second
    /// insert, inside the key's user action.
    #[cfg(test)]
    pub(crate) fn return_at_all_cursors(&self) {
        // GtkTextView refuses a user edit in a read-only view.
        if !self.is_editable() {
            return;
        }
        let buffer = self.buffer();
        let replaces_selection = buffer.selection_bounds().is_some();
        self.imp().plan.set(Some(KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Insert {
                replaces_selection,
                newline: true,
            }),
        }));
        self.arm();
        if let Some((mut start, mut end)) = buffer.selection_bounds() {
            buffer.delete(&mut start, &mut end);
        }
        let indent = if self.is_auto_indent() {
            line_indent(&self.full_text(), buffer.cursor_position().max(0) as usize)
        } else {
            String::new()
        };
        let mut at = buffer.iter_at_offset(buffer.cursor_position());
        buffer.insert(&mut at, "\n");
        if !indent.is_empty() {
            let mut at = buffer.iter_at_offset(buffer.cursor_position());
            buffer.insert(&mut at, &indent);
        }
        self.flush();
    }

    /// Tests: a word completion accepted with Return, as GtkSourceView's
    /// words provider does it: delete the typed prefix, insert the word.
    #[cfg(test)]
    pub(crate) fn accept_word_at_all_cursors(&self, typed: &str, word: &str) {
        // GtkTextView refuses a user edit in a read-only view.
        if !self.is_editable() {
            return;
        }
        let buffer = self.buffer();
        self.imp().plan.set(Some(KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Insert {
                replaces_selection: false,
                newline: true,
            }),
        }));
        self.arm();
        let cursor = buffer.cursor_position();
        let mut begin = buffer.iter_at_offset(cursor - typed.chars().count() as i32);
        let mut finish = buffer.iter_at_offset(cursor);
        buffer.delete(&mut begin, &mut finish);
        let mut at = buffer.iter_at_offset(buffer.cursor_position());
        buffer.insert(&mut at, word);
        self.flush();
    }

    // ----- M4c: matches ----------------------------------------------------

    fn full_text(&self) -> String {
        let buffer = self.buffer();
        buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .to_string()
    }

    /// Ctrl+D. With an empty primary, the first press selects the word under
    /// it. Each later press adds a selection at the next occurrence of the
    /// primary's text after the most recently added cursor, wrapping past the
    /// end of the file. Matching is case-sensitive, and whole-word while the
    /// primary is still the word Ctrl+D selected.
    pub fn add_next_match(&self) -> bool {
        let buffer = self.buffer();
        let text = self.full_text();
        let primary = primary_selection(&buffer);
        if primary.is_empty() {
            let Some((start, end)) = word_at(&text, primary.head) else {
                crate::log!("cursors", "no word at the cursor to match");
                return false;
            };
            buffer.select_range(
                &buffer.iter_at_offset(end as i32),
                &buffer.iter_at_offset(start as i32),
            );
            self.imp().word_session.set(Some((start, end)));
            self.merge_extras();
            self.changed();
            crate::log!(
                "cursors",
                "selected the word at {start}..{end} for matching"
            );
            return true;
        }
        let (start, end) = (primary.start(), primary.end());
        let needle: String = text.chars().skip(start).take(end - start).collect();
        let whole_word = self.imp().word_session.get() == Some((start, end));
        let matches = find_matches(&text, &needle, whole_word);
        let taken: Vec<(usize, usize)> = self
            .cursor_set()
            .selections()
            .iter()
            .map(|selection| (selection.start(), selection.end()))
            .collect();
        let after = self
            .imp()
            .extras
            .borrow()
            .last()
            .map(|extra| extra.end(&buffer))
            .unwrap_or(end);
        let Some((found_start, found_end)) = next_match(&matches, after, &taken) else {
            crate::log!(
                "cursors",
                "no more matches for {needle:?} ({} cursors)",
                self.extra_count() + 1
            );
            return false;
        };
        self.push_extra(Selection::new(found_start, found_end));
        if let Some(extra) = self.imp().extras.borrow().last() {
            self.scroll_mark_onscreen(&extra.head);
        }
        crate::log!(
            "cursors",
            "added the next match at {found_start}..{found_end} ({} extras)",
            self.extra_count()
        );
        true
    }

    /// Ctrl+Shift+L: a selection at every occurrence of the primary's text
    /// (the word under an empty primary first), by Ctrl+D's rules. Returns
    /// how many extras there are afterwards.
    pub fn add_all_matches(&self) -> usize {
        let buffer = self.buffer();
        if primary_selection(&buffer).is_empty() && !self.add_next_match() {
            return 0;
        }
        let started = std::time::Instant::now();
        let primary = primary_selection(&buffer);
        let text = self.full_text();
        let (start, end) = (primary.start(), primary.end());
        let needle: String = text.chars().skip(start).take(end - start).collect();
        let whole_word = self.imp().word_session.get() == Some((start, end));
        let added: Vec<Selection> = find_matches(&text, &needle, whole_word)
            .into_iter()
            .map(|(match_start, match_end)| Selection::new(match_start, match_end))
            .filter(|selection| !selections_conflict(*selection, primary))
            .collect();
        self.push_extras(&added);
        let extras = self.extra_count();
        crate::log!(
            "cursors",
            "added every match of {needle:?}: {extras} extras in {:?}",
            started.elapsed()
        );
        extras
    }

    // ----- M4c: copy, cut and paste ----------------------------------------

    /// Copy (and, for `cut`, delete) every cursor's selection, joined by
    /// newlines in document order. Returns false, so GtkTextView's own
    /// handler runs, when there are no extras or no cursor has a selection.
    fn copy_selections(&self, cut: bool) -> bool {
        if self.imp().extras.borrow().is_empty() {
            return false;
        }
        let set = self.cursor_set();
        let is_block = self.imp().block.get().is_some();
        // A block keeps its short (empty) rows, so the clipboard has one line
        // per row; free cursors copy only what they selected (M4c).
        let copied = if is_block {
            copy_rows(&self.full_text(), set.selections())
        } else {
            copy_text(&self.full_text(), set.selections())
        };
        let Some(copied) = copied else {
            return false;
        };
        self.set_clipboard_text(&copied);
        BLOCK_CLIPBOARD.with(|slot| *slot.borrow_mut() = is_block.then(|| copied.clone()));
        let pieces = set.selections().iter().filter(|s| !s.is_empty()).count();
        if cut && self.is_editable() {
            self.flush();
            let buffer = self.buffer();
            buffer.begin_user_action();
            REPLAYING.with(|flag| flag.set(true));
            for selection in set.selections().iter().rev().filter(|s| !s.is_empty()) {
                let mut begin = buffer.iter_at_offset(selection.start() as i32);
                let mut finish = buffer.iter_at_offset(selection.end() as i32);
                buffer.delete(&mut begin, &mut finish);
            }
            REPLAYING.with(|flag| flag.set(false));
            buffer.end_user_action();
            self.clear_goals();
            self.imp().block.set(None);
            self.merge_extras();
        }
        self.queue_draw();
        self.changed();
        crate::log!(
            "cursors",
            "{} {pieces} selection(s) as {} line(s)",
            if cut { "cut" } else { "copied" },
            copied.split('\n').count()
        );
        true
    }

    /// Paste with extras: read the clipboard, then [`Self::paste_text`]. The
    /// read is asynchronous; the edit itself happens in one go inside the
    /// callback, so it is still one user action and one undo step.
    fn paste_at_all_cursors(&self) -> bool {
        let extras = !self.imp().extras.borrow().is_empty();
        let block_pending = BLOCK_CLIPBOARD.with(|slot| slot.borrow().is_some());
        if !self.is_editable() || (!extras && !block_pending) {
            return false;
        }
        #[cfg(test)]
        {
            let held = self.imp().test_clipboard.borrow().clone();
            if let Some(text) = held {
                self.paste_received(&text);
                return true;
            }
        }
        let weak = self.downgrade();
        self.clipboard()
            .read_text_async(gtk::gio::Cancellable::NONE, move |result| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(Some(text)) => view.paste_received(&text),
                    Ok(None) => crate::log!("cursors", "paste: the clipboard has no text"),
                    Err(error) => crate::log!("cursors", "paste: {error}"),
                }
            });
        true
    }

    /// The clipboard text has arrived. With extras it goes to every cursor
    /// (M4c). At one cursor it is a block paste when it is exactly the last
    /// block copy, and otherwise the plain paste GtkTextView would have done.
    fn paste_received(&self, text: &str) {
        if !self.imp().extras.borrow().is_empty() {
            self.paste_text(text);
            return;
        }
        let is_block = BLOCK_CLIPBOARD.with(|slot| slot.borrow().as_deref() == Some(text));
        if is_block {
            self.paste_block(text);
            return;
        }
        // The clipboard has moved on; later pastes go straight to GTK.
        BLOCK_CLIPBOARD.with(|slot| *slot.borrow_mut() = None);
        let buffer = self.buffer();
        let editable = self.is_editable();
        buffer.begin_user_action();
        buffer.delete_selection(true, editable);
        buffer.insert_interactive_at_cursor(text, editable);
        buffer.end_user_action();
        self.scroll_mark_onscreen(&buffer.get_insert());
    }

    /// Paste a copied block at the one cursor: row *i* at the cursor's
    /// column on the cursor's line + *i*, no padding, new lines past the end,
    /// one undo step (M4d).
    fn paste_block(&self, text: &str) {
        self.flush();
        let buffer = self.buffer();
        let editable = self.is_editable();
        let tab_width = self.tab_width().max(1) as usize;
        buffer.begin_user_action();
        buffer.delete_selection(true, editable);
        let full = self.full_text();
        let at = block_point_at(&full, buffer.cursor_position().max(0) as usize, tab_width);
        let plan = block_paste_plan(&full, at, text, tab_width);
        REPLAYING.with(|flag| flag.set(true));
        for edit in plan.edits.iter().rev() {
            let mut begin = buffer.iter_at_offset(edit.start as i32);
            if edit.end > edit.start {
                let mut finish = buffer.iter_at_offset(edit.end as i32);
                buffer.delete(&mut begin, &mut finish);
            }
            let mut at = buffer.iter_at_offset(edit.start as i32);
            buffer.insert(&mut at, &edit.text);
        }
        REPLAYING.with(|flag| flag.set(false));
        buffer.end_user_action();
        self.scroll_mark_onscreen(&buffer.get_insert());
        self.changed();
        crate::log!(
            "cursors",
            "pasted a block of {} row(s) at {}:{}",
            text.split('\n').count(),
            at.line + 1,
            at.column + 1
        );
    }

    fn set_clipboard_text(&self, text: &str) {
        #[cfg(test)]
        {
            let mut slot = self.imp().test_clipboard.borrow_mut();
            if slot.is_some() {
                *slot = Some(text.to_string());
                return;
            }
        }
        self.clipboard().set_text(text);
    }

    /// Tests: route copy and paste through a private slot holding `text`.
    #[cfg(test)]
    pub(crate) fn use_test_clipboard(&self, text: &str) {
        *self.imp().test_clipboard.borrow_mut() = Some(text.to_string());
    }

    #[cfg(test)]
    pub(crate) fn test_clipboard(&self) -> Option<String> {
        self.imp().test_clipboard.borrow().clone()
    }

    /// Put clipboard text at every cursor: one line each when the line count
    /// matches the cursor count, the whole text at each otherwise.
    pub(crate) fn paste_text(&self, clipboard: &str) {
        self.flush();
        let buffer = self.buffer();
        let selections = self.cursor_set().selections().to_vec();
        let pieces = paste_pieces(clipboard, selections.len());
        let spread = pieces.len() > 1 && pieces.first().is_some_and(|piece| piece != clipboard);
        buffer.begin_user_action();
        REPLAYING.with(|flag| flag.set(true));
        for (selection, piece) in selections.iter().zip(pieces.iter()).rev() {
            if !selection.is_empty() {
                let mut begin = buffer.iter_at_offset(selection.start() as i32);
                let mut finish = buffer.iter_at_offset(selection.end() as i32);
                buffer.delete(&mut begin, &mut finish);
            }
            let mut at = buffer.iter_at_offset(selection.start() as i32);
            buffer.insert(&mut at, piece);
        }
        REPLAYING.with(|flag| flag.set(false));
        buffer.end_user_action();
        self.clear_goals();
        self.imp().block.set(None);
        self.merge_extras();
        self.scroll_mark_onscreen(&buffer.get_insert());
        self.queue_draw();
        self.changed();
        crate::log!(
            "cursors",
            "pasted at {} cursors ({})",
            selections.len(),
            if spread {
                "one line each"
            } else {
                "the whole text at each"
            }
        );
    }

    // ----- test-facing editing -------------------------------------------

    /// What a typed key becomes: GtkTextView deletes the primary selection,
    /// then inserts at the cursor, inside one user action. Calling the same
    /// buffer API gives the tests the real replay path.
    pub fn type_at_all_cursors(&self, text: &str) {
        // GtkTextView refuses a user edit in a read-only view.
        if !self.is_editable() {
            return;
        }
        let buffer = self.buffer();
        let replaces_selection = buffer.selection_bounds().is_some();
        self.imp().plan.set(Some(KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Insert {
                replaces_selection,
                newline: text == "\n" || (text.starts_with('\n') && text[1..].trim().is_empty()),
            }),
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
        // GtkTextView refuses a user edit in a read-only view.
        if !self.is_editable() {
            return;
        }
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
            draw_inner(self, gtk::TextViewLayer::AboveText, &snapshot, true);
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

/// Tests: forget the last block copy, so it cannot leak from one test into
/// the next on the shared GTK test thread.
#[cfg(test)]
pub(crate) fn clear_block_clipboard() {
    BLOCK_CLIPBOARD.with(|slot| *slot.borrow_mut() = None);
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
///
/// M4c: the extras' selections are drawn whether or not the view has focus,
/// as GTK draws the primary's; their carets only while it has focus, as GTK
/// hides the primary's.
fn draw(view: &GimbalView, layer: gtk::TextViewLayer, snapshot: &gtk::Snapshot) {
    draw_inner(view, layer, snapshot, view.has_focus());
}

/// The first and last character offsets on the lines the view shows now.
/// Only cursors in this range are drawn (M4c culling): `iter_location` is
/// the costly call, and a cursor off screen needs none.
fn visible_offsets(view: &GimbalView) -> (usize, usize) {
    let rect = view.visible_rect();
    let (top, _) = view.line_at_y(rect.y());
    let (mut bottom, _) = view.line_at_y(rect.y() + rect.height());
    bottom.forward_to_line_end();
    (
        top.offset().max(0) as usize,
        bottom.offset().max(0) as usize,
    )
}

fn draw_inner(
    view: &GimbalView,
    layer: gtk::TextViewLayer,
    snapshot: &gtk::Snapshot,
    carets: bool,
) {
    if view.imp().extras.borrow().is_empty() {
        return;
    }
    if layer == gtk::TextViewLayer::AboveText && !carets {
        return;
    }
    let buffer = view.buffer();
    let (top, bottom) = visible_offsets(view);
    let primary = primary_selection(&buffer);
    // Read the marks first, then draw: drawing asks the layout for positions,
    // which must not happen while the extras are borrowed.
    let visible: Vec<Selection> = view
        .imp()
        .extras
        .borrow()
        .iter()
        .map(|extra| extra.selection(&buffer))
        .filter(|selection| selection.end() >= top && selection.start() <= bottom)
        .filter(|selection| !selections_conflict(*selection, primary))
        .collect();
    if visible.is_empty() {
        return;
    }
    let width = view.caret_width();
    match layer {
        gtk::TextViewLayer::BelowText => {
            let color = view.selection_rgba();
            for selection in visible.iter().filter(|selection| !selection.is_empty()) {
                let start = selection.start().max(top);
                let end = selection.end().min(bottom);
                for rect in selection_rects(view, &buffer, start, end, width) {
                    snapshot.append_color(&color, &rect);
                }
            }
        }
        gtk::TextViewLayer::AboveText => {
            let color = view.color();
            for selection in visible.iter().filter(|selection| selection.is_empty()) {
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
/// approximated by its first visual line; `caret_width` is worked out once
/// per frame by the caller.
fn selection_rects(
    view: &GimbalView,
    buffer: &sourceview5::Buffer,
    start: usize,
    end: usize,
    caret_width: f32,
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
            x + caret_width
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
