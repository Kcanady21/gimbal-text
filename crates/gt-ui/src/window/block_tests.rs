// SPDX-License-Identifier: GPL-3.0-or-later
//! M4d: block (column) selection. Each test goes through what the real keys
//! and gestures reach: the toggle command on the window, GtkTextView's
//! `move-cursor` with `extend_selection` (Shift+arrows), the clipboard
//! signals through the view's test clipboard slot, and the `text.undo`
//! action. The pure block model and the click/drag decision have their unit
//! tests in `gt_core::cursors`.

use super::*;
use crate::cursors::clear_block_clipboard;
use crate::window::tests::{buffer_text, open_cursor_scratch, test_window_with_project};
use gtk::MovementStep;

fn ranges(tab: &Tab) -> Vec<(usize, usize)> {
    tab.view
        .cursor_set()
        .selections()
        .iter()
        .map(|selection| (selection.start(), selection.end()))
        .collect()
}

fn place(tab: &Tab, offset: usize) {
    tab.buffer
        .place_cursor(&tab.buffer.iter_at_offset(offset as i32));
}

fn shift(tab: &Tab, step: MovementStep, count: i32) {
    tab.view.emit_move_cursor(step, count, true);
}

fn done(ui: &Rc<EditorWindow>, project: &Path) {
    clear_block_clipboard();
    ui.gtk_window().destroy();
    let _ = std::fs::remove_dir_all(project);
}

/// Block mode on, then a block from `start` by `down` lines and `right`
/// columns of Shift+arrows.
fn block(ui: &Rc<EditorWindow>, tab: &Tab, start: usize, down: i32, right: i32) {
    place(tab, start);
    if !tab.view.block_mode() {
        ui.toggle_block_mode();
    }
    for _ in 0..down {
        shift(tab, MovementStep::DisplayLines, 1);
    }
    for _ in 0..right.abs() {
        shift(tab, MovementStep::LogicalPositions, right.signum());
    }
}

#[gtk::test]
fn shift_arrows_in_block_mode_select_a_rectangle_and_typing_replaces_it() {
    let (ui, project) = test_window_with_project();
    let text = "abcdefg\nabcdefg\nabcdefg\nabcdefg";
    let tab = open_cursor_scratch(&ui, &project, "block.txt", text);
    block(&ui, &tab, 1, 2, 3);
    assert_eq!(ranges(&tab), vec![(1, 4), (9, 12), (17, 20)]);
    assert_eq!(
        tab.buffer.cursor_position(),
        20,
        "the head row is the primary"
    );
    assert_eq!(ui.status_cursor.text(), "Ln 3, Col 5 · block 3×3");

    tab.view.type_at_all_cursors("x");
    assert_eq!(buffer_text(&tab), "axefg\naxefg\naxefg\nabcdefg");
    assert_eq!(
        tab.view.cursor_count(),
        3,
        "a column of carets after typing"
    );
    assert!(tab.view.activate_action("text.undo", None).is_ok());
    assert_eq!(buffer_text(&tab), text, "one undo");
    done(&ui, &project);
}

#[gtk::test]
fn a_short_line_inside_a_block_is_clipped_and_never_padded() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "short.txt", "abcdef\nab\n\nabcdef");
    block(&ui, &tab, 1, 3, 3);
    assert_eq!(ranges(&tab), vec![(1, 4), (8, 9), (10, 10), (12, 15)]);
    tab.view.type_at_all_cursors("X");
    assert_eq!(buffer_text(&tab), "aXef\naX\nX\naXef", "no spaces added");
    done(&ui, &project);
}

#[gtk::test]
fn the_head_keeps_its_column_across_a_short_line() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "keep.txt", "abcdef\nab\nabcdef");
    // A zero-width block at column 4: a caret per row.
    block(&ui, &tab, 4, 1, 0);
    assert_eq!(ranges(&tab), vec![(4, 4), (9, 9)], "the short line's end");
    shift(&tab, MovementStep::DisplayLines, 1);
    assert_eq!(
        ranges(&tab),
        vec![(4, 4), (9, 9), (14, 14)],
        "column 4 again"
    );
    assert_eq!(ui.status_cursor.text(), "Ln 3, Col 5 · block 3×0");
    done(&ui, &project);
}

#[gtk::test]
fn block_columns_count_tabs() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "tabs.txt", "\tab\n1234567");
    let width = tab.view.tab_width() as i32;
    // From column 0, Shift+Right to the tab width plus one: the tab and `a`
    // on line 1, the same number of columns on line 2.
    block(&ui, &tab, 0, 1, width + 1);
    let rows = ranges(&tab);
    assert_eq!(rows[0], (0, 2), "the tab and a");
    assert_eq!(rows[1], (4, 4 + width as usize + 1));
    done(&ui, &project);
}

#[gtk::test]
fn shift_left_back_to_zero_width_leaves_a_column_of_carets() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "zero.txt", "abcdef\nabcdef");
    block(&ui, &tab, 2, 1, 2);
    assert_eq!(ranges(&tab), vec![(2, 4), (9, 11)]);
    shift(&tab, MovementStep::LogicalPositions, -1);
    shift(&tab, MovementStep::LogicalPositions, -1);
    assert_eq!(ranges(&tab), vec![(2, 2), (9, 9)]);
    // And past the anchor the block grows to the left.
    shift(&tab, MovementStep::LogicalPositions, -1);
    assert_eq!(ranges(&tab), vec![(1, 2), (8, 9)]);
    // Shift+End takes the head to the head line's end.
    shift(&tab, MovementStep::DisplayLineEnds, 1);
    assert_eq!(ranges(&tab), vec![(2, 6), (9, 13)]);
    done(&ui, &project);
}

#[gtk::test]
fn plain_movement_turns_a_block_into_cursors_that_move() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "plain.txt", "abcdef\nabcdef\nabcdef");
    block(&ui, &tab, 1, 2, 2);
    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, 1, false);
    let heads: Vec<usize> = tab
        .view
        .cursor_set()
        .selections()
        .iter()
        .map(|s| s.head)
        .collect();
    assert_eq!(
        heads,
        vec![3, 10, 17],
        "each selection collapsed to its end"
    );
    assert_eq!(
        tab.view.block_summary(),
        Some(None),
        "block mode on, no block"
    );
    assert_eq!(ui.status_cursor.text(), "Ln 3, Col 4 · block · 3 cursors");

    // With free cursors, Shift+Right extends each one (M4c), even in block
    // mode.
    shift(&tab, MovementStep::LogicalPositions, 1);
    assert_eq!(ranges(&tab), vec![(3, 4), (10, 11), (17, 18)]);
    done(&ui, &project);
}

#[gtk::test]
fn escape_collapses_a_block_and_the_toggle_turns_the_mode_off() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "esc.txt", "abc\nabc\nabc");
    block(&ui, &tab, 0, 2, 1);
    assert_eq!(tab.view.cursor_count(), 3);
    assert!(ui.escape_collapses(&tab));
    assert_eq!(tab.view.cursor_count(), 1);
    assert_eq!(tab.view.block_summary(), Some(None), "the mode stays on");
    ui.toggle_block_mode();
    assert_eq!(tab.view.block_summary(), None);
    assert_eq!(ui.status_cursor.text(), "Ln 3, Col 2");
    done(&ui, &project);
}

#[gtk::test]
fn vim_mode_turns_block_mode_off_and_refuses_it() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "vim.txt", "abc\nabc");
    ui.toggle_block_mode();
    assert!(tab.view.block_mode());
    ui.set_vim_mode(true);
    assert!(!tab.view.block_mode(), "Vim turns it off");
    ui.toggle_block_mode();
    assert!(!tab.view.block_mode(), "and refuses it");
    ui.set_vim_mode(false);
    done(&ui, &project);
}

#[gtk::test]
fn a_block_copy_keeps_short_rows_and_cut_is_one_undo_step() {
    let (ui, project) = test_window_with_project();
    let text = "abcdef\nab\nabcdef";
    let tab = open_cursor_scratch(&ui, &project, "copy.txt", text);
    tab.view.use_test_clipboard("");
    block(&ui, &tab, 3, 2, 2);
    tab.view.emit_copy_clipboard();
    assert_eq!(tab.view.test_clipboard().as_deref(), Some("de\n\nde"));

    tab.view.emit_cut_clipboard();
    assert_eq!(buffer_text(&tab), "abcf\nab\nabcf");
    assert!(tab.view.activate_action("text.undo", None).is_ok());
    assert_eq!(buffer_text(&tab), text);
    done(&ui, &project);
}

#[gtk::test]
fn a_copied_block_pastes_as_a_block_at_one_cursor() {
    let (ui, project) = test_window_with_project();
    let text = "abcdef\nab\nabcdef";
    let tab = open_cursor_scratch(&ui, &project, "paste.txt", text);
    tab.view.use_test_clipboard("");
    block(&ui, &tab, 1, 1, 2);
    tab.view.emit_copy_clipboard();
    assert_eq!(tab.view.test_clipboard().as_deref(), Some("bc\nb"));

    tab.view.collapse_cursors();
    place(&tab, 16);
    tab.view.emit_paste_clipboard();
    assert_eq!(
        buffer_text(&tab),
        "abcdef\nab\nabcdefbc\nb",
        "row 1 at the cursor, row 2 on a new last line"
    );
    assert!(tab.view.activate_action("text.undo", None).is_ok());
    assert_eq!(buffer_text(&tab), text, "one undo");

    // Once the clipboard holds other text, a paste is plain again.
    tab.view.use_test_clipboard("plain\ntext");
    place(&tab, 0);
    tab.view.emit_paste_clipboard();
    assert_eq!(buffer_text(&tab), "plain\ntextabcdef\nab\nabcdef");
    done(&ui, &project);
}

#[gtk::test]
fn lines_paste_one_per_row_into_a_block() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "spread.txt", "abcd\nabcd\nabcd");
    block(&ui, &tab, 1, 2, 2);
    tab.view.use_test_clipboard("1\n2\n3");
    tab.view.emit_paste_clipboard();
    assert_eq!(buffer_text(&tab), "a1d\na2d\na3d");
    done(&ui, &project);
}

#[gtk::test]
fn a_read_only_view_never_changes_through_the_extra_cursors() {
    let (ui, project) = test_window_with_project();
    let text = "abc\nabc\nabc";
    let tab = open_cursor_scratch(&ui, &project, "ro.txt", text);
    tab.view.set_editable(false);
    place(&tab, 0);
    tab.view.toggle_cursor_at(5);
    tab.view.toggle_cursor_at(9);
    // Backspace at offset 0 goes straight to the extras (the edge path).
    tab.view.backspace_at_all_cursors();
    tab.view.use_test_clipboard("zz");
    tab.view.emit_paste_clipboard();
    tab.view.emit_cut_clipboard();
    assert_eq!(buffer_text(&tab), text, "nothing changed");
    done(&ui, &project);
}
