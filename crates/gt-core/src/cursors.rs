// SPDX-License-Identifier: GPL-3.0-or-later
//! M4b: the multiple-cursor model.
//!
//! A [`CursorSet`] is a sorted, merged list of selections in character
//! offsets, one of them primary. GtkTextView has one insert mark and one
//! selection, so the UI keeps the primary there and draws the rest from this
//! model. The module is pure: it takes text as `&str` and never touches GTK.
//!
//! Offsets count `char`s, the unit GtkTextIter's `offset()` uses, not bytes.
//! A display column counts tabs to the next tab stop (the view's tab width)
//! and ignores combining marks, so "the same display column on the line
//! above" means what it looks like.

/// One selection: an anchor and a head. The head is where typing goes; the
/// pair may be reversed. Offsets are characters, clamped to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn caret(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    pub fn start(self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// The same range, anchor first.
    pub fn normalized(self) -> Self {
        Self::new(self.start(), self.end())
    }

    fn reversed(self) -> bool {
        self.head < self.anchor
    }
}

/// One replacement of `[start, end)` with `text`, in character offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Edit {
    pub fn new(start: usize, end: usize, text: impl Into<String>) -> Self {
        Self {
            start,
            end,
            text: text.into(),
        }
    }

    pub fn removed(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn inserted(&self) -> usize {
        self.text.chars().count()
    }

    /// How much an offset after this edit moves.
    pub fn delta(&self) -> isize {
        self.inserted() as isize - self.removed() as isize
    }
}

/// Edits sorted by start, to be applied back to front so earlier offsets stay
/// valid.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditPlan {
    pub edits: Vec<Edit>,
}

impl EditPlan {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Apply to `text`. Test-facing; the view applies the same plan through
    /// GtkTextIters.
    pub fn apply(&self, text: &str) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        let mut edits = self.edits.clone();
        edits.sort_by_key(|edit| edit.start);
        for edit in edits.iter().rev() {
            let start = edit.start.min(chars.len());
            let end = edit.end.min(chars.len()).max(start);
            chars.splice(start..end, edit.text.chars());
        }
        chars.into_iter().collect()
    }

    /// Map one offset through the plan. `after` says where an offset exactly
    /// at an insertion (or at the start of a replacement) goes: after the new
    /// text when true, before it when false.
    pub fn map_offset(&self, offset: usize, after: bool) -> usize {
        let mut edits = self.edits.clone();
        edits.sort_by_key(|edit| edit.start);
        let mut delta: isize = 0;
        for edit in &edits {
            if edit.end < offset {
                delta += edit.delta();
                continue;
            }
            if edit.start > offset {
                break;
            }
            if edit.start == offset && edit.end == offset {
                if after {
                    delta += edit.inserted() as isize;
                }
                continue;
            }
            if edit.start <= offset && offset < edit.end {
                let base = edit.start as isize + delta;
                return (base + if after { edit.inserted() as isize } else { 0 }).max(0) as usize;
            }
            if edit.end == offset {
                delta += edit.delta();
            }
        }
        (offset as isize + delta).max(0) as usize
    }
}

/// Which way a delete at an empty cursor goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteDirection {
    /// Backspace: the character before the head.
    Before,
    /// Delete: the character after the head.
    After,
}

/// How much a delete removes at a caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteUnit {
    /// One grapheme, what plain Backspace and Delete remove.
    Grapheme,
    /// One word, what Ctrl+Backspace and Ctrl+Delete remove.
    Word,
}

/// One delete key's direction and unit, decided before GtkTextView sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeleteRequest {
    pub direction: DeleteDirection,
    pub unit: DeleteUnit,
}

impl DeleteRequest {
    pub fn new(direction: DeleteDirection, unit: DeleteUnit) -> Self {
        Self { direction, unit }
    }
}

/// A key reduced to what the cursor model needs. `gt-core` has no GTK, so the
/// UI maps GDK keys to these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A printable character, including Space.
    Character(char),
    Return,
    Tab,
    BackSpace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// Anything else, including modifier keys pressed alone, Escape and the
    /// function keys.
    Other,
}

/// The modifiers the key plan cares about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
}

impl Modifiers {
    /// No modifier at all.
    pub fn plain(self) -> bool {
        !self.control && !self.alt && !self.shift && !self.super_key
    }

    /// A shortcut modifier, as opposed to Shift (which only changes the
    /// character a printable key inserts).
    fn command(self) -> bool {
        self.control || self.alt || self.super_key
    }
}

/// What the capture key controller should do before GtkTextView handles the
/// key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Let GtkTextView handle the key normally.
    Proceed,
    /// The primary has nothing to delete, so delete at the extras here.
    DeleteAtExtras(DeleteRequest),
}

/// The edit a key can cause, used by the buffer signal handlers when they
/// queue the primary's edit for replay at the extras.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEdit {
    /// Text is inserted. When the primary had a selection, typing replaces
    /// it; at a caret extra the insertion must not delete a character.
    ///
    /// `newline` marks Return (M4e): the view gives each extra its own
    /// line's indentation instead of copying the primary's.
    Insert {
        replaces_selection: bool,
        newline: bool,
    },
    /// Backspace or Delete.
    Delete(DeleteRequest),
}

/// The whole decision for one key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPlan {
    /// Open one user action before GtkTextView edits, so one undo covers the
    /// primary and every replay.
    pub arm: bool,
    pub action: KeyAction,
    pub edit: Option<KeyEdit>,
}

/// Decide what a key press does, before GtkTextView sees it.
///
/// `at_start` and `at_end` describe the primary caret, and are only
/// meaningful when it has no selection. Arming only for keys that can edit is
/// what keeps Ctrl+Z, Ctrl+Shift+Z, Ctrl+S and Ctrl+F working while extras
/// exist: GtkTextHistory disables undo and redo while a user action is open
/// (`gtk-4.22.4/gtk/gtktexthistory.c:628`).
pub fn key_plan(
    key: Key,
    modifiers: Modifiers,
    has_extras: bool,
    primary_has_selection: bool,
    at_start: bool,
    at_end: bool,
) -> KeyPlan {
    // Movement keys (M4c) never arm and never collapse here: GtkTextView
    // turns them into `move-cursor`, and the view moves every cursor from
    // that signal, so the step GTK chose is the step every cursor takes.
    match key {
        // A printable key, Return or an input-method commit. The commit is
        // still armed because the key that triggers it is one of these.
        Key::Character(_) | Key::Return if !modifiers.command() => KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Insert {
                replaces_selection: primary_has_selection,
                newline: key == Key::Return,
            }),
        },
        // Plain Tab inserts; Shift+Tab and the other chords are not replayed.
        Key::Tab if modifiers.plain() => KeyPlan {
            arm: true,
            action: KeyAction::Proceed,
            edit: Some(KeyEdit::Insert {
                replaces_selection: primary_has_selection,
                newline: false,
            }),
        },
        // Shift+Delete is Cut, and Ctrl+Shift+Delete/Backspace delete a
        // paragraph (`gtk-4.22.4/gtk/gtktextview.c:1917,1986`). Neither is
        // replayed in this round; Alt and Super are shortcuts too.
        Key::BackSpace | Key::Delete
            if !(modifiers.alt
                || modifiers.super_key
                || (modifiers.control && modifiers.shift)
                || (key == Key::Delete && modifiers.shift)) =>
        {
            let direction = if key == Key::BackSpace {
                DeleteDirection::Before
            } else {
                DeleteDirection::After
            };
            let unit = if modifiers.control {
                DeleteUnit::Word
            } else {
                DeleteUnit::Grapheme
            };
            let request = DeleteRequest::new(direction, unit);
            let at_edge = match direction {
                DeleteDirection::Before => at_start,
                DeleteDirection::After => at_end,
            };
            KeyPlan {
                arm: true,
                action: if has_extras && !primary_has_selection && at_edge {
                    KeyAction::DeleteAtExtras(request)
                } else {
                    KeyAction::Proceed
                },
                edit: Some(KeyEdit::Delete(request)),
            }
        }
        _ => KeyPlan {
            arm: false,
            action: KeyAction::Proceed,
            edit: None,
        },
    }
}

/// What Escape should do after the hover and signature popovers have had
/// their turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscapeAction {
    /// Nothing is open and there are no extras.
    Nothing,
    /// The completion popup is visible: close it and leave the extras alone.
    CloseCompletion,
    /// Nothing else is open: drop the extras.
    CollapseCursors,
}

/// Escape's decision, from what is actually shown rather than a flag that can
/// stick after a `show` whose popup never appeared.
pub fn escape_action(completion_visible: bool, extra_count: usize) -> EscapeAction {
    if completion_visible {
        EscapeAction::CloseCompletion
    } else if extra_count > 0 {
        EscapeAction::CollapseCursors
    } else {
        EscapeAction::Nothing
    }
}

/// The nearest offset to a click: `line` is the logical line at the point's
/// y (0-based), `column` the display column at its x. A column past the
/// line's end stops at the line's end; a line at or past the line count — a
/// point below the last line — is the end of the buffer.
pub fn nearest_offset(text: &str, line: usize, column: usize, tab_width: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let line_count = chars.iter().filter(|character| **character == '\n').count() + 1;
    if line >= line_count {
        return chars.len();
    }
    let Some((start, end)) = line_range(&chars, line) else {
        return chars.len();
    };
    offset_at_column(&chars, start, end, column, tab_width)
}

/// The primary selection's index is kept across merges even when a merge
/// swallows it; the merged range then becomes the primary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorSet {
    selections: Vec<Selection>,
    primary: usize,
}

impl CursorSet {
    /// A set with one selection.
    pub fn new(primary: Selection) -> Self {
        Self {
            selections: vec![primary],
            primary: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.selections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selections.is_empty()
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    pub fn primary(&self) -> Selection {
        self.selections[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn extras(&self) -> impl Iterator<Item = &Selection> {
        self.selections
            .iter()
            .enumerate()
            .filter(move |(index, _)| *index != self.primary)
            .map(|(_, selection)| selection)
    }

    pub fn extra_count(&self) -> usize {
        self.selections.len().saturating_sub(1)
    }

    /// A set from a primary and any number of extras, merged once (M4c).
    /// Adding them one by one sorts the whole set on every add, which is
    /// quadratic at a thousand cursors.
    pub fn with_extras(primary: Selection, extras: impl IntoIterator<Item = Selection>) -> Self {
        let mut set = Self::new(primary);
        set.selections.extend(extras);
        set.normalize(primary);
        set
    }

    /// Replace the primary, keeping every extra. This is how a click, an
    /// arrow or GtkTextView's own edit enters the model. Overlaps merge.
    pub fn set_primary(&mut self, selection: Selection) {
        if let Some(slot) = self.selections.get_mut(self.primary) {
            *slot = selection;
        }
        self.normalize(selection);
    }

    /// Add a selection. The current primary stays primary unless the new
    /// selection's merge swallows it.
    pub fn add(&mut self, selection: Selection) {
        let old_primary = self.primary();
        self.selections.push(selection);
        self.normalize(old_primary);
    }

    /// Add a selection and make it the primary, as Shift+Alt+click does: the
    /// buffer caret then sits under the pointer.
    pub fn add_primary(&mut self, selection: Selection) {
        self.selections.push(selection);
        self.normalize(selection);
    }

    /// Remove the selection at `index`. Removing the primary promotes the
    /// nearest remaining selection.
    pub fn remove(&mut self, index: usize) -> bool {
        if self.selections.len() <= 1 || index >= self.selections.len() {
            return false;
        }
        self.selections.remove(index);
        if index == self.primary {
            self.primary = index.saturating_sub(1).min(self.selections.len() - 1);
        } else if index < self.primary {
            self.primary -= 1;
        }
        self.normalize(self.primary());
        true
    }

    /// Remove a cursor exactly at `offset` (a collapsed selection). Returns
    /// whether one was there. The primary is never removed this way.
    pub fn remove_caret_at(&mut self, offset: usize) -> bool {
        let found = self
            .selections
            .iter()
            .enumerate()
            .find(|(index, selection)| {
                *index != self.primary && selection.is_empty() && selection.head == offset
            })
            .map(|(index, _)| index);
        match found {
            Some(index) => {
                self.selections.remove(index);
                if index < self.primary {
                    self.primary -= 1;
                }
                true
            }
            None => false,
        }
    }

    /// Escape: only the primary remains.
    pub fn collapse(&mut self) {
        let primary = self.primary();
        self.selections = vec![primary];
        self.primary = 0;
    }

    /// Shift+Alt+Up/Down: a caret on the line above or below the outermost
    /// selection in that direction, at the same display column, stopping at
    /// that line's end. The primary does not move.
    pub fn line_caret(&self, text: &str, tab_width: usize, down: bool) -> Option<Selection> {
        self.line_caret_at(text, tab_width, down, None)
            .map(|(selection, _)| selection)
    }

    /// [`Self::line_caret`] with a goal column (M4c). `goal` is the display
    /// column the run of Shift+Alt+Up/Down started at; `None` takes the
    /// outermost selection's own column. The column used is returned so the
    /// caller can keep it for the next press, the way Up/Down keep theirs
    /// across short lines.
    pub fn line_caret_at(
        &self,
        text: &str,
        tab_width: usize,
        down: bool,
        goal: Option<usize>,
    ) -> Option<(Selection, usize)> {
        let chars: Vec<char> = text.chars().collect();
        let outer = if down {
            self.selections
                .iter()
                .max_by_key(|selection| selection.end())?
        } else {
            self.selections
                .iter()
                .min_by_key(|selection| selection.start())?
        };
        let origin = if down { outer.end() } else { outer.start() };
        let (line_start, line_end) = line_bounds(&chars, origin);
        let line = line_number(&chars, line_start);
        let target = if down {
            if line_end >= chars.len() {
                return None;
            }
            line + 1
        } else {
            if line == 0 {
                return None;
            }
            line - 1
        };
        let (target_start, target_end) = line_range(&chars, target)?;
        let column = goal
            .unwrap_or_else(|| display_column(&chars, line_start, origin.min(line_end), tab_width));
        let offset = offset_at_column(&chars, target_start, target_end, column, tab_width);
        Some((Selection::caret(offset), column))
    }

    /// Replace every selection by `text`.
    pub fn insert_plan(&self, text: &str) -> EditPlan {
        let mut edits: Vec<Edit> = self
            .selections
            .iter()
            .map(|selection| Edit::new(selection.start(), selection.end(), text))
            .collect();
        edits.sort_by_key(|edit| edit.start);
        EditPlan { edits }
    }

    /// Delete every selection, or one grapheme before/after every empty one.
    /// Ranges that overlap merge so a character is removed once.
    pub fn delete_plan(&self, text: &str, direction: DeleteDirection) -> EditPlan {
        let chars: Vec<char> = text.chars().collect();
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for selection in &self.selections {
            if !selection.is_empty() {
                ranges.push((selection.start(), selection.end()));
                continue;
            }
            match direction {
                DeleteDirection::Before => {
                    if let Some(start) = previous_grapheme(&chars, selection.head) {
                        ranges.push((start, selection.head));
                    }
                }
                DeleteDirection::After => {
                    if let Some(end) = next_grapheme(&chars, selection.head) {
                        ranges.push((selection.head, end));
                    }
                }
            }
        }
        merged_plan(ranges)
    }

    /// Map every selection through an edit plan, keeping the primary. This is
    /// how a second view's or the language server's edit reaches the model.
    pub fn map_through(&mut self, plan: &EditPlan) {
        let primary = self.primary();
        for selection in &mut self.selections {
            selection.anchor = plan.map_offset(selection.anchor, false);
            selection.head = plan.map_offset(selection.head, true);
        }
        self.normalize(primary);
    }

    /// Sort by position, merge overlaps and shared endpoints, and restore the
    /// primary. The primary is identified by value, so a merge that swallows
    /// it keeps the merged range primary.
    fn normalize(&mut self, primary: Selection) {
        if self.selections.is_empty() {
            self.selections.push(primary);
            self.primary = 0;
            return;
        }
        let mut items: Vec<(Selection, bool)> = self
            .selections
            .drain(..)
            .map(|selection| (selection, selection == primary))
            .collect();
        items.sort_by_key(|(selection, is_primary)| {
            (selection.start(), selection.end(), !*is_primary)
        });
        let mut merged: Vec<(Selection, bool)> = Vec::new();
        for (selection, is_primary) in items {
            let Some((current, current_primary)) = merged.last_mut() else {
                merged.push((selection, is_primary));
                continue;
            };
            if selections_conflict(*current, selection) {
                let start = current.start().min(selection.start());
                let end = current.end().max(selection.end());
                let reversed = if *current_primary {
                    current.reversed()
                } else {
                    selection.reversed()
                };
                *current = if reversed {
                    Selection::new(end, start)
                } else {
                    Selection::new(start, end)
                };
                *current_primary = *current_primary || is_primary;
            } else {
                merged.push((selection, is_primary));
            }
        }
        self.primary = merged
            .iter()
            .position(|(_, is_primary)| *is_primary)
            .unwrap_or(0);
        self.selections = merged.into_iter().map(|(selection, _)| selection).collect();
    }
}

/// Whether two selections are one cursor: they overlap, or they touch and
/// at least one is a caret. Two selections that only touch (`0..2` and
/// `2..4`, as Ctrl+Shift+L finds in `abab`) stay separate, as VS Code keeps
/// them (M4c); a caret at a selection's edge, or two carets on one offset,
/// merge.
pub fn selections_conflict(a: Selection, b: Selection) -> bool {
    let overlap = a.start() < b.end() && b.start() < a.end();
    let touch = a.end() == b.start() || b.end() == a.start();
    overlap || (touch && (a.is_empty() || b.is_empty()))
}

/// A plan of deletion ranges, overlapping ones merged, with no empty edits.
fn merged_plan(mut ranges: Vec<(usize, usize)>) -> EditPlan {
    ranges.retain(|(start, end)| end > start);
    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some((_, last_end)) if start <= *last_end => {
                *last_end = (*last_end).max(end);
            }
            _ => merged.push((start, end)),
        }
    }
    EditPlan {
        edits: merged
            .into_iter()
            .map(|(start, end)| Edit::new(start, end, ""))
            .collect(),
    }
}

fn line_bounds(chars: &[char], offset: usize) -> (usize, usize) {
    let offset = offset.min(chars.len());
    let start = chars[..offset]
        .iter()
        .rposition(|character| *character == '\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let end = chars[start..]
        .iter()
        .position(|character| *character == '\n')
        .map(|index| start + index)
        .unwrap_or(chars.len());
    (start, end)
}

fn line_number(chars: &[char], line_start: usize) -> usize {
    chars[..line_start.min(chars.len())]
        .iter()
        .filter(|character| **character == '\n')
        .count()
}

fn line_range(chars: &[char], line: usize) -> Option<(usize, usize)> {
    let mut current = 0;
    let mut start = 0;
    for (index, character) in chars.iter().enumerate() {
        if current == line {
            let end = chars[start..]
                .iter()
                .position(|character| *character == '\n')
                .map(|offset| start + offset)
                .unwrap_or(chars.len());
            return Some((start, end));
        }
        if *character == '\n' {
            current += 1;
            start = index + 1;
        }
    }
    (current == line).then_some((start, chars.len()))
}

fn display_column(chars: &[char], line_start: usize, offset: usize, tab_width: usize) -> usize {
    let mut column = 0;
    for character in chars
        .get(line_start..offset.min(chars.len()))
        .unwrap_or_default()
    {
        if *character == '\t' {
            column = next_tab_stop(column, tab_width);
        } else if !is_combining(*character) {
            column += 1;
        }
    }
    column
}

fn offset_at_column(
    chars: &[char],
    line_start: usize,
    line_end: usize,
    column: usize,
    tab_width: usize,
) -> usize {
    let mut current = 0;
    let mut index = line_start;
    while index < line_end {
        if current >= column {
            // Never stop between a character and the combining marks that
            // follow it (M4d: a block edge at "é" written as e + U+0301).
            while index < line_end && is_combining(chars[index]) {
                index += 1;
            }
            return index;
        }
        let character = chars[index];
        let next = if character == '\t' {
            next_tab_stop(current, tab_width)
        } else if is_combining(character) {
            current
        } else {
            current + 1
        };
        if current < column && next > column {
            // The target is inside this tab; sit at its left edge.
            return index;
        }
        current = next;
        index += 1;
    }
    line_end
}

fn next_tab_stop(column: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    ((column / width) + 1) * width
}

fn previous_grapheme(chars: &[char], offset: usize) -> Option<usize> {
    let offset = offset.min(chars.len());
    if offset == 0 {
        return None;
    }
    let mut index = offset - 1;
    // A CRLF pair is one deletion.
    if chars[index] == '\n' && index > 0 && chars[index - 1] == '\r' {
        index -= 1;
    }
    while index > 0 && is_combining(chars[index]) {
        index -= 1;
    }
    Some(index)
}

fn next_grapheme(chars: &[char], offset: usize) -> Option<usize> {
    if offset >= chars.len() {
        return None;
    }
    if chars[offset] == '\r' && chars.get(offset + 1) == Some(&'\n') {
        return Some(offset + 2);
    }
    let mut index = offset + 1;
    while index < chars.len() && is_combining(chars[index]) {
        index += 1;
    }
    Some(index)
}

/// The combining ranges a text editor must keep with their base. This is the
/// small set the spike needs; a full Unicode table is a later dependency.
fn is_combining(character: char) -> bool {
    matches!(character as u32,
        0x0300..=0x036f
        | 0x1ab0..=0x1aff
        | 0x1dc0..=0x1dff
        | 0x20d0..=0x20ff
        | 0xfe20..=0xfe2f
        | 0x200d
        | 0xfe0e
        | 0xfe0f)
}

// ----- M4c: matches, copy and paste -----------------------------------------

/// A character that belongs to a word for Ctrl+D: a letter, a digit or `_`,
/// the identifier characters of most languages.
fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The word under or just before `offset`, as `[start, end)` character
/// offsets. A caret right after a word picks that word, as VS Code's Ctrl+D
/// does. `None` when neither side of the caret is a word character.
pub fn word_at(text: &str, offset: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let offset = offset.min(chars.len());
    let at = chars.get(offset).copied().is_some_and(is_word_char);
    let before = offset > 0 && is_word_char(chars[offset - 1]);
    if !at && !before {
        return None;
    }
    let mut start = offset;
    while start > 0 && is_word_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = offset;
    while end < chars.len() && is_word_char(chars[end]) {
        end += 1;
    }
    Some((start, end))
}

/// Every occurrence of `needle` in `text`, left to right and not
/// overlapping, as `[start, end)` character offsets. The match is
/// case-sensitive. With `whole_word`, a match must not have a word character
/// right before or right after it.
pub fn find_matches(text: &str, needle: &str, whole_word: bool) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let needle_chars = needle.chars().count();
    let mut matches = Vec::new();
    // Walk the byte matches once, counting characters as we go, so a long
    // file costs one pass rather than one conversion per match.
    let mut chars_so_far = 0;
    let mut bytes_so_far = 0;
    for (byte, _) in text.match_indices(needle) {
        chars_so_far += text[bytes_so_far..byte].chars().count();
        bytes_so_far = byte;
        let start = chars_so_far;
        if whole_word {
            let before = text[..byte].chars().next_back().is_some_and(is_word_char);
            let after = text[byte + needle.len()..]
                .chars()
                .next()
                .is_some_and(is_word_char);
            if before || after {
                continue;
            }
        }
        matches.push((start, start + needle_chars));
    }
    matches
}

/// Ctrl+D's next match: the first of `matches` that starts at or after
/// `after` and overlaps none of `taken`, wrapping to the start of the file.
/// `None` when every match is taken.
pub fn next_match(
    matches: &[(usize, usize)],
    after: usize,
    taken: &[(usize, usize)],
) -> Option<(usize, usize)> {
    // A taken caret (an empty range) blocks nothing; a taken selection blocks
    // every match it overlaps.
    let free = |range: &&(usize, usize)| {
        !taken
            .iter()
            .any(|other| other.0 < other.1 && range.0 < other.1 && other.0 < range.1)
    };
    matches
        .iter()
        .filter(|range| range.0 >= after)
        .find(free)
        .or_else(|| matches.iter().find(free))
        .copied()
}

/// What Copy puts on the clipboard with several cursors: every non-empty
/// selection's text, in document order, joined by `\n`. `None` when no
/// cursor has a selection, so the caller keeps GtkTextView's own copy.
pub fn copy_text(text: &str, selections: &[Selection]) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut ranges: Vec<(usize, usize)> = selections
        .iter()
        .filter(|selection| !selection.is_empty())
        .map(|selection| {
            (
                selection.start().min(chars.len()),
                selection.end().min(chars.len()),
            )
        })
        .collect();
    if ranges.is_empty() {
        return None;
    }
    ranges.sort();
    Some(
        ranges
            .iter()
            .map(|(start, end)| chars[*start..*end].iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// What Paste puts at each of `cursors` cursors, in document order. When
/// the clipboard holds exactly one line per cursor (one trailing newline is
/// ignored), each cursor gets its own line; otherwise every cursor gets the
/// whole text. CRLF line ends split like LF.
pub fn paste_pieces(clipboard: &str, cursors: usize) -> Vec<String> {
    if cursors <= 1 {
        return vec![clipboard.to_string(); cursors.max(1)];
    }
    let body = clipboard
        .strip_suffix("\r\n")
        .or_else(|| clipboard.strip_suffix('\n'))
        .unwrap_or(clipboard);
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if lines.len() == cursors {
        lines.into_iter().map(str::to_string).collect()
    } else {
        vec![clipboard.to_string(); cursors]
    }
}

// ----- M4e: the rest of the editor ------------------------------------------

/// The leading spaces and tabs of the line holding `offset`: the indent a new
/// line after it gets, which is what GtkSourceView's default indenter does
/// (it copies the current line's indentation). M4e gives each extra cursor
/// its own line's indent this way instead of the primary's.
pub fn line_indent(text: &str, offset: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let (start, end) = line_bounds(&chars, offset);
    chars[start..end]
        .iter()
        .take_while(|character| **character == ' ' || **character == '\t')
        .collect()
}

/// Where an accepted completion goes at an extra cursor (M4e): the same
/// typed `prefix` before it and `suffix` after it as at the primary are
/// replaced, when that text is there. Returns `(start, end, prefix_matched)`;
/// a prefix that doesn't match is left alone (the text is inserted at the
/// cursor) and reported so the caller can log it.
pub fn completion_span(
    text: &str,
    head: usize,
    prefix: &str,
    suffix: &str,
) -> (usize, usize, bool) {
    let chars: Vec<char> = text.chars().collect();
    let head = head.min(chars.len());
    let prefix: Vec<char> = prefix.chars().collect();
    let suffix: Vec<char> = suffix.chars().collect();
    let prefix_matched = head >= prefix.len() && chars[head - prefix.len()..head] == prefix[..];
    let start = if prefix_matched {
        head - prefix.len()
    } else {
        head
    };
    let suffix_matched =
        head + suffix.len() <= chars.len() && chars[head..head + suffix.len()] == suffix[..];
    let end = if suffix_matched {
        head + suffix.len()
    } else {
        head
    };
    (start, end, prefix_matched || prefix.is_empty())
}

// ----- M4d: block selection --------------------------------------------------

/// A block corner: a line (0-based) and a display column (tabs counted to the
/// tab width, combining marks taking no column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockPoint {
    pub line: usize,
    pub column: usize,
}

impl BlockPoint {
    pub fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

/// Where each line starts, computed once, so a block of a thousand rows
/// costs one pass over the text instead of one per row.
fn line_starts(chars: &[char]) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, character) in chars.iter().enumerate() {
        if *character == '\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn line_end_at(chars: &[char], starts: &[usize], line: usize) -> usize {
    starts
        .get(line + 1)
        .map(|next| next - 1)
        .unwrap_or(chars.len())
}

/// The block corner at `offset`: its line and display column.
pub fn block_point_at(text: &str, offset: usize, tab_width: usize) -> BlockPoint {
    let chars: Vec<char> = text.chars().collect();
    let offset = offset.min(chars.len());
    let (start, _) = line_bounds(&chars, offset);
    BlockPoint::new(
        line_number(&chars, start),
        display_column(&chars, start, offset, tab_width),
    )
}

/// The display column of `line`'s end, or `None` past the last line.
pub fn line_end_column(text: &str, line: usize, tab_width: usize) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    let starts = line_starts(&chars);
    let start = *starts.get(line)?;
    let end = line_end_at(&chars, &starts, line);
    Some(display_column(&chars, start, end, tab_width))
}

/// The offset of a block corner: its column on its line, stopping at the
/// line's end (and at the last line, past the end of the text).
pub fn block_point_offset(text: &str, point: BlockPoint, tab_width: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let starts = line_starts(&chars);
    let line = point.line.min(starts.len() - 1);
    let end = line_end_at(&chars, &starts, line);
    offset_at_column(&chars, starts[line], end, point.column, tab_width)
}

/// The widest line end, in display columns, over lines `top..=bottom`: how
/// far right Shift+Right can take a block before nothing more is selected.
pub fn widest_line_end(text: &str, top: usize, bottom: usize, tab_width: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let starts = line_starts(&chars);
    let last = starts.len() - 1;
    (top.min(last)..=bottom.min(last))
        .map(|line| {
            let end = line_end_at(&chars, &starts, line);
            display_column(&chars, starts[line], end, tab_width)
        })
        .max()
        .unwrap_or(0)
}

/// The number of lines in `text` (a final newline starts an empty line).
pub fn line_count(text: &str) -> usize {
    text.chars().filter(|character| *character == '\n').count() + 1
}

/// The block between `anchor` and `head`: one selection per line, top to
/// bottom, from the left column to the right, each stopping at its line's
/// end (Kyle: no padding). A line shorter than the left column gets a caret
/// at its end. Each selection points the way anchor → head goes, so the
/// head side is where typing would extend. The second value is the index of
/// the head's row, which the caller makes the primary.
pub fn block_selections(
    text: &str,
    anchor: BlockPoint,
    head: BlockPoint,
    tab_width: usize,
) -> (Vec<Selection>, usize) {
    let chars: Vec<char> = text.chars().collect();
    let starts = line_starts(&chars);
    let last = starts.len() - 1;
    let anchor_line = anchor.line.min(last);
    let head_line = head.line.min(last);
    let (top, bottom) = (anchor_line.min(head_line), anchor_line.max(head_line));
    let (left, right) = (
        anchor.column.min(head.column),
        anchor.column.max(head.column),
    );
    let head_on_left = head.column < anchor.column;
    let selections = (top..=bottom)
        .map(|line| {
            let start = starts[line];
            let end = line_end_at(&chars, &starts, line);
            let from = offset_at_column(&chars, start, end, left, tab_width);
            let to = offset_at_column(&chars, start, end, right, tab_width);
            if head_on_left {
                Selection::new(to, from)
            } else {
                Selection::new(from, to)
            }
        })
        .collect();
    (selections, head_line - top)
}

/// What Copy puts on the clipboard for a block: every row's text in
/// document order, joined by `\n`, **including** empty rows, so the
/// clipboard has one line per block row (M4d). `None` when every row is
/// empty (a column of carets), so the caller copies nothing, as GTK does.
pub fn copy_rows(text: &str, selections: &[Selection]) -> Option<String> {
    if selections.iter().all(|selection| selection.is_empty()) {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut rows: Vec<Selection> = selections.iter().map(|s| s.normalized()).collect();
    rows.sort_by_key(|selection| selection.start());
    Some(
        rows.iter()
            .map(|selection| {
                chars[selection.start().min(chars.len())..selection.end().min(chars.len())]
                    .iter()
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Pasting a copied block at one caret (M4d): line *i* of `block` goes in at
/// `at`'s display column on line `at.line + i`. A line shorter than that
/// column gets the text at its end (no padding); rows past the last line are
/// added as new lines at the end. The plan is applied back to front as one
/// undo step.
pub fn block_paste_plan(text: &str, at: BlockPoint, block: &str, tab_width: usize) -> EditPlan {
    let chars: Vec<char> = text.chars().collect();
    let starts = line_starts(&chars);
    let rows: Vec<&str> = block
        .split('\n')
        .map(|row| row.strip_suffix('\r').unwrap_or(row))
        .collect();
    let mut edits = Vec::new();
    let mut appended = String::new();
    for (index, row) in rows.iter().enumerate() {
        let line = at.line + index;
        if let Some(&start) = starts.get(line) {
            let end = line_end_at(&chars, &starts, line);
            let offset = offset_at_column(&chars, start, end, at.column, tab_width);
            if !row.is_empty() {
                edits.push(Edit::new(offset, offset, *row));
            }
        } else {
            appended.push('\n');
            appended.push_str(row);
        }
    }
    if !appended.is_empty() {
        edits.push(Edit::new(chars.len(), chars.len(), appended));
    }
    edits.sort_by_key(|edit| edit.start);
    EditPlan { edits }
}

/// The two pointer gestures that can make a block (M4d).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockGesture {
    /// Shift+Alt with the primary button: a click adds or removes a cursor.
    ShiftAlt,
    /// The middle button with no modifier: a click pastes the primary
    /// selection.
    Middle,
}

/// Which block gesture a press starts, if any. Buttons are GDK's numbers
/// (1 primary, 2 middle).
pub fn block_gesture(button: u32, modifiers: Modifiers) -> Option<BlockGesture> {
    match button {
        1 if modifiers.shift && modifiers.alt && !modifiers.control && !modifiers.super_key => {
            Some(BlockGesture::ShiftAlt)
        }
        2 if modifiers.plain() => Some(BlockGesture::Middle),
        _ => None,
    }
}

/// GTK's drag threshold test (`gtk_drag_check_threshold_double`): a move of
/// more than `threshold` pixels on either axis.
pub fn passed_drag_threshold(dx: f64, dy: f64, threshold: i32) -> bool {
    dx.abs() > f64::from(threshold) || dy.abs() > f64::from(threshold)
}

/// What a release does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockRelease {
    /// A Shift+Alt click: add or remove a cursor at the press point.
    ToggleCursor,
    /// A middle click: paste the primary selection at the press point.
    PastePrimary,
    /// A drag: the block is already made; nothing more to do.
    EndBlock,
}

pub fn block_release(gesture: BlockGesture, dragged: bool) -> BlockRelease {
    match (gesture, dragged) {
        (_, true) => BlockRelease::EndBlock,
        (BlockGesture::ShiftAlt, false) => BlockRelease::ToggleCursor,
        (BlockGesture::Middle, false) => BlockRelease::PastePrimary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_that_swallows_the_primary_keeps_it_primary() {
        let mut set = CursorSet::new(Selection::new(4, 6));
        set.add(Selection::caret(0));
        set.add(Selection::caret(10));
        set.add(Selection::new(2, 5));
        assert_eq!(set.len(), 3);
        // 2..5 and 4..6 touch and merge into 2..6, which contains the old
        // primary, so that merged range is primary.
        let merged = set.primary();
        assert_eq!((merged.start(), merged.end()), (2, 6));
        let starts: Vec<usize> = set.selections().iter().map(|s| s.start()).collect();
        assert_eq!(starts, vec![0, 2, 10]);
    }

    #[test]
    fn adding_a_range_that_touches_the_primary_keeps_the_merged_primary() {
        let mut set = CursorSet::new(Selection::caret(5));
        set.add(Selection::new(5, 9));
        assert_eq!(set.len(), 1);
        assert!(!set.primary().is_empty());
        assert_eq!((set.primary().start(), set.primary().end()), (5, 9));
    }

    #[test]
    fn a_removed_primary_promotes_a_neighbour() {
        let mut set = CursorSet::new(Selection::caret(5));
        set.add(Selection::caret(0));
        set.add(Selection::caret(10));
        let primary = set.primary_index();
        assert!(set.remove(primary));
        assert_eq!(set.len(), 2);
        assert_eq!(set.primary().head, 0);
    }

    #[test]
    fn the_primary_survives_a_merge_with_extras() {
        let mut set = CursorSet::new(Selection::new(2, 8));
        set.add(Selection::caret(0));
        set.add(Selection::caret(20));
        set.add(Selection::new(7, 12));
        assert_eq!(set.len(), 3);
        assert_eq!((set.primary().start(), set.primary().end()), (2, 12));
    }

    #[test]
    fn above_and_below_count_tabs_as_display_columns() {
        // Column 5 on line 1: a, tab to 4, b. Its end is offset 3.
        let text = "a\tb\ncd\n\nlonger line";
        let set = CursorSet::new(Selection::caret(3));
        // No line above the first.
        assert!(set.line_caret(text, 4, false).is_none());
        let below = set.line_caret(text, 4, true).expect("line 2");
        // Line 2 is short: the cursor stops at its end (offset 6).
        assert_eq!(below.head, 6);
        assert_eq!(set.selections()[0].head, 3, "the primary did not move");
    }

    #[test]
    fn above_a_short_line_stops_at_its_end() {
        let text = "ab\nlonger line";
        let set = CursorSet::new(Selection::caret(14)); // the second line's end
        let above = set.line_caret(text, 4, false).expect("line 1");
        assert_eq!(above.head, 2, "the end of the short first line");
    }

    #[test]
    fn a_cursor_below_the_last_line_is_not_added() {
        let text = "one\ntwo";
        let set = CursorSet::new(Selection::caret(7));
        assert!(set.line_caret(text, 4, true).is_none());
        assert!(set.line_caret(text, 4, true).is_none());
    }

    #[test]
    fn insert_plan_replaces_each_selection_and_keeps_offsets_valid() {
        let mut set = CursorSet::new(Selection::new(0, 2));
        set.add(Selection::caret(6));
        let plan = set.insert_plan("x");
        assert_eq!(plan.apply("abcdefgh"), "xcdefxgh");
    }

    #[test]
    fn insert_plan_handles_multibyte_and_combining_text() {
        let text = "café e\u{301}té";
        let mut set = CursorSet::new(Selection::caret(4)); // after é
        set.add(Selection::caret(7)); // after the combining e
        let plan = set.insert_plan("·");
        assert_eq!(plan.apply(text), "café· e\u{301}·té");
        let mapped = text.chars().count();
        assert_eq!(plan.apply(text).chars().count(), mapped + 2);
    }

    #[test]
    fn a_delete_plan_removes_a_whole_grapheme() {
        let text = "ae\u{301}b";
        let set = CursorSet::new(Selection::caret(3)); // after e + accent
        let plan = set.delete_plan(text, DeleteDirection::Before);
        assert_eq!(plan.apply(text), "ab");
        let mut set = CursorSet::new(Selection::caret(1));
        set.add(Selection::caret(3));
        let plan = set.delete_plan("ae\u{301}b", DeleteDirection::After);
        // The two ranges touch (1..3 and 3..4), so one edit removes the
        // grapheme pair and the b together.
        assert_eq!(plan.edits.len(), 1);
        assert_eq!(plan.apply("ae\u{301}b"), "a");
    }

    #[test]
    fn backspace_at_offset_zero_and_delete_at_the_end_do_nothing() {
        let set = CursorSet::new(Selection::caret(0));
        assert!(set.delete_plan("abc", DeleteDirection::Before).is_empty());
        let end = "abc".chars().count();
        let set = CursorSet::new(Selection::caret(end));
        assert!(set.delete_plan("abc", DeleteDirection::After).is_empty());
    }

    #[test]
    fn delete_plans_merge_overlapping_ranges() {
        let mut set = CursorSet::new(Selection::new(1, 4));
        set.add(Selection::new(3, 6));
        let plan = set.delete_plan("abcdefgh", DeleteDirection::Before);
        assert_eq!(plan.edits.len(), 1);
        assert_eq!((plan.edits[0].start, plan.edits[0].end), (1, 6));
        assert_eq!(plan.apply("abcdefgh"), "agh");
    }

    #[test]
    fn mapping_an_offset_through_an_edit() {
        let plan = EditPlan {
            edits: vec![Edit::new(2, 3, "XYZ")],
        };
        assert_eq!(plan.map_offset(0, true), 0);
        assert_eq!(plan.map_offset(2, false), 2);
        assert_eq!(plan.map_offset(2, true), 5);
        assert_eq!(plan.map_offset(3, false), 5);
        assert_eq!(plan.map_offset(4, false), 6);
    }

    #[test]
    fn mapping_a_cursor_set_through_an_insertion() {
        let mut set = CursorSet::new(Selection::caret(2));
        set.add(Selection::caret(6));
        let plan = EditPlan {
            edits: vec![Edit::new(4, 4, "ab")],
        };
        set.map_through(&plan);
        let heads: Vec<usize> = set.selections().iter().map(|s| s.head).collect();
        assert_eq!(heads, vec![2, 8]);
    }

    #[test]
    fn a_caret_can_be_removed_by_offset_but_never_the_primary() {
        let mut set = CursorSet::new(Selection::caret(1));
        set.add(Selection::caret(4));
        set.add(Selection::caret(8));
        assert!(set.remove_caret_at(4));
        assert_eq!(set.len(), 2);
        assert!(!set.remove_caret_at(1));
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn collapsing_leaves_only_the_primary() {
        let mut set = CursorSet::new(Selection::new(3, 7));
        set.add(Selection::caret(0));
        set.add(Selection::caret(12));
        set.collapse();
        assert_eq!(set.len(), 1);
        assert_eq!(set.primary().start(), 3);
        assert_eq!(set.primary().end(), 7);
    }

    fn plain() -> Modifiers {
        Modifiers::default()
    }

    fn control() -> Modifiers {
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    }

    #[test]
    fn shortcuts_do_not_arm_a_user_action() {
        for (key, modifiers) in [
            (Key::Character('z'), control()),
            (
                Key::Character('z'),
                Modifiers {
                    control: true,
                    shift: true,
                    ..Modifiers::default()
                },
            ),
            (Key::Character('s'), control()),
            (Key::Character('f'), control()),
            (Key::Other, control()),
        ] {
            let plan = key_plan(key, modifiers, true, false, false, false);
            assert!(!plan.arm, "{key:?} armed");
            assert_eq!(plan.action, KeyAction::Proceed);
            assert_eq!(plan.edit, None);
        }
    }

    #[test]
    fn editing_keys_arm() {
        for (key, modifiers, edit) in [
            (
                Key::Character('x'),
                plain(),
                KeyEdit::Insert {
                    replaces_selection: false,
                    newline: false,
                },
            ),
            (
                Key::Return,
                plain(),
                KeyEdit::Insert {
                    replaces_selection: false,
                    newline: true,
                },
            ),
            (
                Key::Tab,
                plain(),
                KeyEdit::Insert {
                    replaces_selection: false,
                    newline: false,
                },
            ),
        ] {
            let plan = key_plan(key, modifiers, true, false, false, false);
            assert!(plan.arm, "{key:?} did not arm");
            assert_eq!(plan.edit, Some(edit));
        }

        for (key, unit) in [
            (Key::BackSpace, DeleteUnit::Grapheme),
            (Key::Delete, DeleteUnit::Grapheme),
        ] {
            let plan = key_plan(key, plain(), true, false, false, false);
            assert!(plan.arm, "{key:?} did not arm");
            assert!(matches!(
                plan.edit,
                Some(KeyEdit::Delete(DeleteRequest { unit: actual, .. })) if actual == unit
            ));
        }
        for (key, direction) in [
            (Key::BackSpace, DeleteDirection::Before),
            (Key::Delete, DeleteDirection::After),
        ] {
            let plan = key_plan(key, control(), true, false, false, false);
            assert!(plan.arm, "Ctrl+{key:?} did not arm");
            assert_eq!(
                plan.edit,
                Some(KeyEdit::Delete(DeleteRequest::new(
                    direction,
                    DeleteUnit::Word
                )))
            );
        }
    }

    #[test]
    fn cut_and_paragraph_shortcuts_do_not_arm() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        // Shift+Delete is Cut.
        assert!(!key_plan(Key::Delete, shift, true, true, false, false).arm);
        // Ctrl+Shift+Delete and Ctrl+Shift+Backspace delete a paragraph.
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        };
        assert!(!key_plan(Key::Delete, ctrl_shift, true, true, false, false).arm);
        assert!(!key_plan(Key::BackSpace, ctrl_shift, true, false, true, false).arm);
        // Shift+Backspace behaves as Backspace in GtkTextView.
        assert!(key_plan(Key::BackSpace, shift, true, false, true, false).arm);
    }

    #[test]
    fn movement_keys_never_arm_and_never_collapse() {
        // M4c: every cursor moves from GtkTextView's `move-cursor`, so the
        // key plan leaves movement alone, with or without extras.
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let control = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        for key in [
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
        ] {
            for modifiers in [plain(), shift, control] {
                for extras in [false, true] {
                    let plan = key_plan(key, modifiers, extras, false, false, false);
                    assert_eq!(plan.action, KeyAction::Proceed, "{key:?} {modifiers:?}");
                    assert!(!plan.arm, "{key:?} {modifiers:?}");
                    assert_eq!(plan.edit, None, "{key:?} {modifiers:?}");
                }
            }
        }
    }

    #[test]
    fn backspace_at_the_start_deletes_at_the_extras() {
        let plan = key_plan(Key::BackSpace, plain(), true, false, true, false);
        assert_eq!(
            plan.action,
            KeyAction::DeleteAtExtras(DeleteRequest::new(
                DeleteDirection::Before,
                DeleteUnit::Grapheme
            ))
        );
        let plan = key_plan(Key::BackSpace, control(), true, false, true, false);
        assert_eq!(
            plan.action,
            KeyAction::DeleteAtExtras(DeleteRequest::new(
                DeleteDirection::Before,
                DeleteUnit::Word
            ))
        );
    }

    #[test]
    fn delete_at_the_end_deletes_at_the_extras() {
        let plan = key_plan(Key::Delete, plain(), true, false, false, true);
        assert_eq!(
            plan.action,
            KeyAction::DeleteAtExtras(DeleteRequest::new(
                DeleteDirection::After,
                DeleteUnit::Grapheme
            ))
        );
        let plan = key_plan(Key::Delete, control(), true, false, false, true);
        assert_eq!(
            plan.action,
            KeyAction::DeleteAtExtras(DeleteRequest::new(DeleteDirection::After, DeleteUnit::Word))
        );
    }

    #[test]
    fn a_selected_primary_never_routes_a_delete_to_the_extras_early() {
        let plan = key_plan(Key::BackSpace, plain(), true, true, true, true);
        assert_eq!(plan.action, KeyAction::Proceed);
        assert!(matches!(plan.edit, Some(KeyEdit::Delete(_))));
    }

    #[test]
    fn escape_closes_completion_first_then_collapses() {
        assert_eq!(
            escape_action(true, 3),
            EscapeAction::CloseCompletion,
            "a visible completion wins"
        );
        assert_eq!(
            escape_action(false, 3),
            EscapeAction::CollapseCursors,
            "nothing open, so collapse"
        );
        assert_eq!(escape_action(false, 0), EscapeAction::Nothing);
    }

    #[test]
    fn a_click_past_a_lines_end_stops_at_that_line() {
        let text = "abc\ndef\nghi";
        // Line 1 is 4..7; a huge display column clamps to its end.
        assert_eq!(nearest_offset(text, 1, usize::MAX, 4), 7);
        // A tab counts to the next tab stop, so the huge column still clamps.
        assert_eq!(nearest_offset("a\tb\ncd", 0, usize::MAX, 4), 3);
    }

    #[test]
    fn a_click_below_the_last_line_is_the_end_of_the_buffer() {
        let text = "abc\ndef";
        let end = text.chars().count();
        // The UI passes line_count when the point is below the last line.
        assert_eq!(nearest_offset(text, 2, 0, 4), end);
        assert_eq!(nearest_offset(text, 7, 3, 4), end);
        // The last real line, past its end, is the line's end, which is the
        // buffer end when the file has no trailing newline.
        assert_eq!(nearest_offset(text, 1, 99, 4), end);
    }

    // ----- M4c ---------------------------------------------------------------

    #[test]
    fn with_extras_merges_like_adding_one_by_one() {
        let extras = [
            Selection::caret(9),
            Selection::new(2, 4),
            Selection::caret(9),
            Selection::new(3, 6),
            Selection::caret(0),
        ];
        let mut one_by_one = CursorSet::new(Selection::new(5, 7));
        for extra in extras {
            one_by_one.add(extra);
        }
        let at_once = CursorSet::with_extras(Selection::new(5, 7), extras);
        assert_eq!(at_once, one_by_one);
        assert_eq!(at_once.len(), 3, "0, 2..7 (swallowing the primary) and 9");
        assert_eq!((at_once.primary().start(), at_once.primary().end()), (2, 7));
    }

    #[test]
    fn adjacent_selections_stay_separate_but_a_touching_caret_merges() {
        let mut set = CursorSet::new(Selection::new(0, 2));
        set.add(Selection::new(2, 4));
        assert_eq!(set.len(), 2, "abab: two matches of ab");
        set.add(Selection::caret(4));
        assert_eq!(set.len(), 2, "a caret at a selection's end merges into it");
        set.add(Selection::caret(9));
        set.add(Selection::caret(9));
        assert_eq!(set.len(), 3, "two carets on one offset are one");
        assert!(selections_conflict(
            Selection::new(1, 3),
            Selection::new(2, 5)
        ));
        assert!(selections_conflict(
            Selection::caret(2),
            Selection::new(1, 3)
        ));
        assert!(!selections_conflict(
            Selection::caret(1),
            Selection::caret(2)
        ));
    }

    #[test]
    fn shift_alt_down_keeps_the_first_column_across_a_short_line() {
        // From 2:7 (column 6, 0-based) across a 4-character line, the next
        // cursor lands at column 6 again, not at the short line's 4.
        let text = "fn main() {\n    let a = 1;\n    \n    let b = 2;\n";
        let line2 = 12;
        let set = CursorSet::new(Selection::caret(line2 + 6));
        let (short, column) = set.line_caret_at(text, 4, true, None).expect("line 3");
        assert_eq!(column, 6);
        assert_eq!(short.head, 27 + 4, "the short line's end");
        let mut set = set;
        set.add(short);
        let (next, column) = set
            .line_caret_at(text, 4, true, Some(column))
            .expect("line 4");
        assert_eq!(column, 6);
        assert_eq!(next.head, 32 + 6, "column 6 on line 4, not 4");
        // Without the goal the old behaviour stays: the short line's column.
        let (plain, _) = set.line_caret_at(text, 4, true, None).expect("line 4");
        assert_eq!(plain.head, 32 + 4);
    }

    #[test]
    fn word_at_takes_the_word_under_or_just_before_the_caret() {
        let text = "let foo_bar = 1;";
        assert_eq!(word_at(text, 4), Some((4, 11)), "at the word's start");
        assert_eq!(word_at(text, 7), Some((4, 11)), "inside");
        assert_eq!(word_at(text, 11), Some((4, 11)), "right after it");
        assert_eq!(word_at(text, 12), None, "between spaces and '='");
        assert_eq!(word_at("été x", 1), Some((0, 3)), "letters beyond ASCII");
        assert_eq!(word_at("", 0), None);
    }

    #[test]
    fn find_matches_is_case_sensitive_and_counts_characters() {
        let text = "Foo foo é foo foobar";
        assert_eq!(
            find_matches(text, "foo", false),
            vec![(4, 7), (10, 13), (14, 17)]
        );
        assert_eq!(find_matches(text, "foo", true), vec![(4, 7), (10, 13)]);
        assert_eq!(find_matches(text, "Foo", true), vec![(0, 3)]);
        assert!(find_matches(text, "", false).is_empty());
        assert!(find_matches(text, "zzz", false).is_empty());
        // Offsets after a multi-byte character count characters, not bytes.
        assert_eq!(find_matches("ééx ééx", "x", false), vec![(2, 3), (6, 7)]);
        // `_` is a word character, so `foo` in `foo_x` is not a whole word.
        assert!(find_matches("foo_x", "foo", true).is_empty());
    }

    #[test]
    fn next_match_skips_taken_ranges_and_wraps() {
        let matches = [(0, 3), (10, 13), (20, 23)];
        assert_eq!(next_match(&matches, 4, &[(0, 3)]), Some((10, 13)));
        assert_eq!(
            next_match(&matches, 14, &[(0, 3), (10, 13)]),
            Some((20, 23))
        );
        // Past the last match it wraps to the first free one.
        assert_eq!(
            next_match(&matches, 24, &[(10, 13), (20, 23)]),
            Some((0, 3))
        );
        assert_eq!(next_match(&matches, 0, &[(0, 3), (10, 13), (20, 23)]), None);
        // A caret inside a match does not block it.
        assert_eq!(next_match(&matches, 0, &[(1, 1)]), Some((0, 3)));
    }

    #[test]
    fn copy_joins_selections_in_document_order() {
        let text = "alpha\nbeta\ngamma";
        let selections = [
            Selection::new(11, 16),
            Selection::caret(2),
            Selection::new(10, 6),
        ];
        assert_eq!(copy_text(text, &selections).as_deref(), Some("beta\ngamma"));
        assert_eq!(copy_text(text, &[Selection::caret(1)]), None);
        assert_eq!(
            copy_text("été", &[Selection::new(1, 3)]).as_deref(),
            Some("té")
        );
    }

    #[test]
    fn paste_spreads_one_line_per_cursor_or_repeats_the_whole_text() {
        assert_eq!(paste_pieces("a\nb\nc", 3), vec!["a", "b", "c"]);
        assert_eq!(
            paste_pieces("a\nb\nc\n", 3),
            vec!["a", "b", "c"],
            "one trailing newline is ignored"
        );
        assert_eq!(paste_pieces("a\r\nb\r\n", 2), vec!["a", "b"], "CRLF");
        assert_eq!(paste_pieces("a\nb", 3), vec!["a\nb", "a\nb", "a\nb"]);
        assert_eq!(paste_pieces("x", 2), vec!["x", "x"]);
        assert_eq!(paste_pieces("x\ny", 1), vec!["x\ny"]);
    }

    // ----- M4d ---------------------------------------------------------------

    fn caret_text(text: &str, selections: &[Selection]) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        selections
            .iter()
            .map(|selection| chars[selection.start()..selection.end()].iter().collect())
            .collect()
    }

    #[test]
    fn a_block_dragged_in_every_direction_selects_the_same_rectangle() {
        let text = "abcdef\nghijkl\nmnopqr";
        let corners = [
            (BlockPoint::new(0, 1), BlockPoint::new(2, 4)),
            (BlockPoint::new(2, 4), BlockPoint::new(0, 1)),
            (BlockPoint::new(0, 4), BlockPoint::new(2, 1)),
            (BlockPoint::new(2, 1), BlockPoint::new(0, 4)),
        ];
        for (anchor, head) in corners {
            let (rows, primary) = block_selections(text, anchor, head, 4);
            assert_eq!(
                caret_text(text, &rows),
                vec!["bcd", "hij", "nop"],
                "{anchor:?} {head:?}"
            );
            assert_eq!(primary, if head.line == 0 { 0 } else { 2 });
            // The head side is where the selection points.
            let left = head.column < anchor.column;
            assert!(rows.iter().all(|row| (row.head < row.anchor) == left));
        }
    }

    #[test]
    fn short_lines_inside_a_block_get_a_caret_or_a_clipped_row() {
        let text = "abcdef\nab\n\nabcdef";
        let (rows, _) = block_selections(text, BlockPoint::new(0, 1), BlockPoint::new(3, 4), 4);
        assert_eq!(caret_text(text, &rows), vec!["bcd", "b", "", "bcd"]);
        assert_eq!(rows[1].end(), 9, "stops at the short line's end");
        assert!(rows[2].is_empty(), "an empty line gets a caret");
        assert_eq!(rows[2].head, 10);
    }

    #[test]
    fn block_edges_count_tabs_and_sit_at_a_tabs_left_edge() {
        // Line 1: a, tab to column 4, b. Line 2: plain text.
        let text = "a\tb\nabcdef";
        let (rows, _) = block_selections(text, BlockPoint::new(0, 2), BlockPoint::new(1, 5), 4);
        // Column 2 is inside the tab: the row starts at the tab's left edge
        // (offset 1) and runs to column 5 (after `b`).
        assert_eq!(caret_text(text, &rows), vec!["\tb", "cde"]);
    }

    #[test]
    fn block_edges_never_split_a_combining_mark() {
        let text = "e\u{301}xy\nabc";
        let (rows, _) = block_selections(text, BlockPoint::new(0, 1), BlockPoint::new(1, 2), 4);
        assert_eq!(caret_text(text, &rows), vec!["x", "b"]);
        assert_eq!(rows[0].start(), 2, "after the e and its accent");
        let (rows, _) = block_selections(text, BlockPoint::new(0, 0), BlockPoint::new(0, 1), 4);
        assert_eq!(caret_text(text, &rows), vec!["e\u{301}"]);
    }

    #[test]
    fn a_one_line_block_and_a_zero_width_block() {
        let text = "abc\nabc\nabc";
        let (rows, primary) =
            block_selections(text, BlockPoint::new(1, 0), BlockPoint::new(1, 2), 4);
        assert_eq!(caret_text(text, &rows), vec!["ab"]);
        assert_eq!(primary, 0);
        let (rows, primary) =
            block_selections(text, BlockPoint::new(0, 2), BlockPoint::new(2, 2), 4);
        assert!(rows.iter().all(|row| row.is_empty()), "a column of carets");
        assert_eq!(
            rows.iter().map(|row| row.head).collect::<Vec<_>>(),
            vec![2, 6, 10]
        );
        assert_eq!(primary, 2);
        // Past the last line, the block stops at it.
        let (rows, _) = block_selections(text, BlockPoint::new(1, 0), BlockPoint::new(9, 1), 4);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn block_points_and_line_end_columns() {
        let text = "a\tb\nxy";
        assert_eq!(block_point_at(text, 2, 4), BlockPoint::new(0, 4));
        assert_eq!(block_point_at(text, 6, 4), BlockPoint::new(1, 2));
        assert_eq!(line_end_column(text, 0, 4), Some(5));
        assert_eq!(line_end_column(text, 1, 4), Some(2));
        assert_eq!(line_end_column(text, 2, 4), None);
        assert_eq!(line_count(text), 2);
        assert_eq!(line_count("a\n"), 2);
    }

    #[test]
    fn block_point_offsets_and_the_widest_line_end() {
        let text = "abcdef\nab\n\ta";
        assert_eq!(block_point_offset(text, BlockPoint::new(0, 3), 4), 3);
        assert_eq!(
            block_point_offset(text, BlockPoint::new(1, 9), 4),
            9,
            "clamped to the end"
        );
        assert_eq!(
            block_point_offset(text, BlockPoint::new(9, 0), 4),
            10,
            "the last line"
        );
        assert_eq!(widest_line_end(text, 0, 2, 4), 6);
        assert_eq!(
            widest_line_end(text, 1, 2, 4),
            5,
            "the tab counts to column 4"
        );
    }

    #[test]
    fn block_copy_keeps_empty_rows() {
        let text = "abcdef\nab\nabcdef";
        let (rows, _) = block_selections(text, BlockPoint::new(0, 3), BlockPoint::new(2, 5), 4);
        assert_eq!(copy_rows(text, &rows).as_deref(), Some("de\n\nde"));
        let (carets, _) = block_selections(text, BlockPoint::new(0, 1), BlockPoint::new(2, 1), 4);
        assert_eq!(
            copy_rows(text, &carets),
            None,
            "a column of carets copies nothing"
        );
    }

    #[test]
    fn a_block_pastes_down_from_one_caret_without_padding() {
        let text = "abcdef\nab\nabcdef";
        let plan = block_paste_plan(text, BlockPoint::new(0, 3), "XX\nYY\nZZ", 4);
        assert_eq!(plan.apply(text), "abcXXdef\nabYY\nabcZZdef");
        // Rows past the last line become new lines at the end.
        let plan = block_paste_plan(text, BlockPoint::new(2, 1), "1\n2\n3", 4);
        assert_eq!(plan.apply(text), "abcdef\nab\na1bcdef\n2\n3");
        // An empty row inserts nothing.
        let plan = block_paste_plan(text, BlockPoint::new(0, 0), "a\n\nc", 4);
        assert_eq!(plan.apply(text), "aabcdef\nab\ncabcdef");
    }

    #[test]
    fn a_press_starts_a_block_gesture_only_with_shift_alt_or_the_middle_button() {
        let shift_alt = Modifiers {
            shift: true,
            alt: true,
            ..Modifiers::default()
        };
        assert_eq!(block_gesture(1, shift_alt), Some(BlockGesture::ShiftAlt));
        assert_eq!(
            block_gesture(2, Modifiers::default()),
            Some(BlockGesture::Middle)
        );
        assert_eq!(
            block_gesture(1, Modifiers::default()),
            None,
            "a plain click"
        );
        assert_eq!(block_gesture(3, shift_alt), None, "the right button");
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        assert_eq!(
            block_gesture(2, ctrl),
            None,
            "Ctrl+middle is Mango's maximize"
        );
        assert_eq!(
            block_gesture(
                1,
                Modifiers {
                    control: true,
                    ..shift_alt
                }
            ),
            None
        );
    }

    #[test]
    fn a_release_is_a_click_until_the_drag_passes_the_threshold() {
        assert!(
            !passed_drag_threshold(8.0, -8.0, 8),
            "exactly the threshold is still a click"
        );
        assert!(passed_drag_threshold(8.5, 0.0, 8));
        assert!(passed_drag_threshold(0.0, -9.0, 8));
        assert_eq!(
            block_release(BlockGesture::ShiftAlt, false),
            BlockRelease::ToggleCursor
        );
        assert_eq!(
            block_release(BlockGesture::Middle, false),
            BlockRelease::PastePrimary
        );
        assert_eq!(
            block_release(BlockGesture::Middle, true),
            BlockRelease::EndBlock
        );
        assert_eq!(
            block_release(BlockGesture::ShiftAlt, true),
            BlockRelease::EndBlock
        );
    }

    #[test]
    fn shift_alt_down_lands_after_a_combining_mark() {
        let text = "abc\ne\u{301}xy";
        let set = CursorSet::new(Selection::caret(1));
        let below = set.line_caret(text, 4, true).expect("line 2");
        assert_eq!(below.head, 6, "after e + U+0301, not between them");
    }

    // ----- M4e ---------------------------------------------------------------

    #[test]
    fn a_new_line_gets_its_own_lines_indent() {
        let text = "fn a() {\n    one\n\ttwo\nzero";
        assert_eq!(line_indent(text, 14), "    ");
        assert_eq!(line_indent(text, 20), "\t");
        assert_eq!(line_indent(text, 24), "");
        assert_eq!(line_indent("", 0), "");
        assert_eq!(
            line_indent("   ", 3),
            "   ",
            "a blank line keeps its spaces"
        );
    }

    #[test]
    fn a_completion_replaces_the_same_prefix_at_an_extra_when_it_is_there() {
        // `pri|nt` at the primary: prefix "pri", suffix "nt".
        let text = "pri\nxpri\nfoo";
        assert_eq!(completion_span(text, 3, "pri", ""), (0, 3, true));
        assert_eq!(completion_span(text, 8, "pri", ""), (5, 8, true));
        assert_eq!(
            completion_span(text, 12, "pri", ""),
            (12, 12, false),
            "a cursor after foo has no such prefix: insert only"
        );
        assert_eq!(completion_span("prnt", 2, "pr", "nt"), (0, 4, true));
        assert_eq!(
            completion_span("prxy", 2, "pr", "nt"),
            (0, 2, true),
            "no suffix there"
        );
        assert_eq!(
            completion_span("é", 1, "é", ""),
            (0, 1, true),
            "characters, not bytes"
        );
        assert_eq!(completion_span("ab", 1, "", ""), (1, 1, true));
    }
}
