// SPDX-License-Identifier: GPL-3.0-or-later
//! M4c: multiple cursors, complete. Each test goes through what the real
//! keys reach: GtkTextView's `move-cursor`, `copy-clipboard`,
//! `cut-clipboard` and `paste-clipboard` signals, the view's `text.undo`
//! action, or the command registry for Ctrl+D, Ctrl+Shift+L and Ctrl+U.
//! Copy and paste use the view's test clipboard slot, so a test run never
//! touches the desktop's clipboard.

use super::*;
use crate::window::tests::{buffer_text, open_cursor_scratch, settle, test_window_with_project};
use gtk::MovementStep;

fn heads(tab: &Tab) -> Vec<usize> {
    tab.view
        .cursor_set()
        .selections()
        .iter()
        .map(|selection| selection.head)
        .collect()
}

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

fn done(ui: &Rc<EditorWindow>, project: &Path) {
    ui.gtk_window().destroy();
    let _ = std::fs::remove_dir_all(project);
}

#[gtk::test]
fn left_and_right_move_every_cursor_and_shift_extends_each() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "arrows.txt", "abc\nabc\nabc");
    place(&tab, 1);
    tab.view.toggle_cursor_at(5);
    tab.view.toggle_cursor_at(9);

    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, 1, false);
    assert_eq!(heads(&tab), vec![2, 6, 10], "Right moves all three");

    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, 1, true);
    assert_eq!(
        ranges(&tab),
        vec![(2, 3), (6, 7), (10, 11)],
        "Shift+Right extends each cursor's own selection"
    );

    // Left without Shift collapses each selection to its start, as GTK does
    // for the primary, and goes no further.
    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, -1, false);
    assert_eq!(heads(&tab), vec![2, 6, 10]);
    assert_eq!(tab.view.extra_count(), 2);
    done(&ui, &project);
}

#[gtk::test]
fn ctrl_right_moves_every_cursor_by_a_word() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "words.txt", "foo bar\nfoo bar");
    place(&tab, 0);
    tab.view.toggle_cursor_at(8);
    tab.view.emit_move_cursor(MovementStep::Words, 1, false);
    assert_eq!(heads(&tab), vec![3, 11]);
    tab.view.emit_move_cursor(MovementStep::Words, 1, false);
    assert_eq!(heads(&tab), vec![7, 15]);
    tab.view.emit_move_cursor(MovementStep::Words, -1, false);
    assert_eq!(heads(&tab), vec![4, 12]);
    done(&ui, &project);
}

#[gtk::test]
fn up_and_down_keep_each_cursors_goal_across_a_short_line() {
    let (ui, project) = test_window_with_project();
    // Lines start at 0, 7, 10, 17, 24 and 27; lines 1 and 4 are short.
    let text = "abcdef\nab\nabcdef\nabcdef\nab\nabcdef";
    let tab = open_cursor_scratch(&ui, &project, "lines.txt", text);
    place(&tab, 5);
    tab.view.toggle_cursor_at(22);

    tab.view
        .emit_move_cursor(MovementStep::DisplayLines, 1, false);
    assert_eq!(
        heads(&tab),
        vec![9, 26],
        "both stop at the short lines' ends"
    );
    tab.view
        .emit_move_cursor(MovementStep::DisplayLines, 1, false);
    assert_eq!(heads(&tab), vec![15, 32], "both are back at column 5");
    tab.view
        .emit_move_cursor(MovementStep::DisplayLines, -1, false);
    tab.view
        .emit_move_cursor(MovementStep::DisplayLines, -1, false);
    assert_eq!(heads(&tab), vec![5, 22], "and Up retraces it");
    done(&ui, &project);
}

#[gtk::test]
fn home_and_end_move_every_cursor_and_pages_collapse() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "ends.txt", "  ab\n  cd\n  ef");
    crate::log!(
        "cursors",
        "test: smart Home/End is {:?}",
        tab.view.smart_home_end()
    );
    place(&tab, 3);
    tab.view.toggle_cursor_at(8);
    tab.view
        .emit_move_cursor(MovementStep::DisplayLineEnds, 1, false);
    assert_eq!(heads(&tab), vec![4, 9], "End");
    tab.view
        .emit_move_cursor(MovementStep::DisplayLineEnds, -1, false);
    let after_home = heads(&tab);
    assert_eq!(
        after_home[1],
        after_home[0] + 5,
        "Home puts the extra where it puts the primary ({after_home:?})"
    );

    tab.view.emit_move_cursor(MovementStep::Pages, 1, false);
    assert_eq!(tab.view.extra_count(), 0, "PageDown collapses first");

    tab.view.toggle_cursor_at(13);
    tab.view
        .emit_move_cursor(MovementStep::BufferEnds, -1, false);
    assert_eq!(tab.view.extra_count(), 0, "Ctrl+Home collapses first");
    assert_eq!(tab.buffer.cursor_position(), 0);
    done(&ui, &project);
}

#[gtk::test]
fn cursors_that_meet_under_movement_merge() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "meet.txt", "ab");
    place(&tab, 0);
    tab.view.toggle_cursor_at(1);
    assert_eq!(tab.view.extra_count(), 1);
    // The primary cannot go left of 0; the extra moves onto it.
    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, -1, false);
    assert_eq!(tab.view.extra_count(), 0);
    assert_eq!(tab.view.cursor_count() - 1, 0, "no stray marks");
    done(&ui, &project);
}

#[gtk::test]
fn shift_alt_down_keeps_its_column_across_a_short_line() {
    let (ui, project) = test_window_with_project();
    let text = "fn main() {\n    let a = 1;\n    \n    let b = 2;\n";
    let tab = open_cursor_scratch(&ui, &project, "goal.rs", text);
    place(&tab, 12 + 6);
    ui.add_cursor_line(true);
    ui.add_cursor_line(true);
    assert_eq!(heads(&tab), vec![18, 31, 38], "2:7, 3:5 (end), then 4:7");
    done(&ui, &project);
}

#[gtk::test]
fn ctrl_d_selects_the_word_then_adds_whole_word_matches_in_order() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "next.txt", "foo foobar foo baz foo");
    place(&tab, 1);

    ui.add_next_match();
    assert_eq!(
        ranges(&tab),
        vec![(0, 3)],
        "the first press selects the word"
    );
    ui.add_next_match();
    assert_eq!(
        ranges(&tab),
        vec![(0, 3), (11, 14)],
        "whole word: foobar is skipped"
    );
    ui.add_next_match();
    assert_eq!(ranges(&tab), vec![(0, 3), (11, 14), (19, 22)]);
    assert!(!tab.view.add_next_match(), "no match left");
    assert_eq!(tab.view.extra_count(), 2);

    tab.view.type_at_all_cursors("x");
    assert_eq!(buffer_text(&tab), "x foobar x baz x");
    done(&ui, &project);
}

#[gtk::test]
fn ctrl_d_from_a_selection_matches_inside_words_and_wraps() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "wrap.txt", "ab xab ab");
    // A selection made by hand is not a Ctrl+D word, so `ab` inside `xab`
    // counts. Start from the last one so the next press wraps.
    tab.buffer
        .select_range(&tab.buffer.iter_at_offset(9), &tab.buffer.iter_at_offset(7));
    ui.add_next_match();
    assert_eq!(ranges(&tab), vec![(0, 2), (7, 9)], "wrapped to the first");
    ui.add_next_match();
    assert_eq!(ranges(&tab), vec![(0, 2), (4, 6), (7, 9)]);
    done(&ui, &project);
}

#[gtk::test]
fn ctrl_shift_l_adds_every_match_and_the_status_bar_counts_them() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "all.txt", "a1 b a1 c a1");
    place(&tab, 0);
    assert_eq!(ui.status_cursor.text(), "Ln 1, Col 1");

    ui.add_all_matches();
    assert_eq!(ranges(&tab), vec![(0, 2), (5, 7), (10, 12)]);
    assert_eq!(ui.status_cursor.text(), "Ln 1, Col 3 · 3 cursors");

    ui.remove_last_cursor();
    assert_eq!(
        ranges(&tab),
        vec![(0, 2), (5, 7)],
        "Ctrl+U drops the last added"
    );
    assert_eq!(ui.status_cursor.text(), "Ln 1, Col 3 · 2 cursors");

    ui.collapse_cursors();
    assert_eq!(ui.status_cursor.text(), "Ln 1, Col 3");
    done(&ui, &project);
}

#[gtk::test]
fn adjacent_matches_stay_separate_cursors() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "abab.txt", "abab");
    tab.buffer
        .select_range(&tab.buffer.iter_at_offset(2), &tab.buffer.iter_at_offset(0));
    assert_eq!(tab.view.add_all_matches(), 1);
    assert_eq!(ranges(&tab), vec![(0, 2), (2, 4)]);
    tab.view.type_at_all_cursors("x");
    assert_eq!(buffer_text(&tab), "xx", "each ab became an x");
    done(&ui, &project);
}

#[gtk::test]
fn ctrl_u_removes_cursors_newest_first() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "undo.txt", "aaa\nbbb\nccc");
    place(&tab, 0);
    tab.view.toggle_cursor_at(8);
    tab.view.toggle_cursor_at(4);
    assert!(tab.view.remove_last_cursor());
    assert_eq!(heads(&tab), vec![0, 8], "the cursor at 4 was added last");
    assert!(tab.view.remove_last_cursor());
    assert!(!tab.view.remove_last_cursor(), "only the primary is left");
    done(&ui, &project);
}

#[gtk::test]
fn shift_alt_click_inside_a_selected_extra_removes_it() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "sel.txt", "one two one");
    place(&tab, 0);
    tab.view.add_all_matches();
    assert_eq!(tab.view.extra_count(), 1);
    assert!(
        !tab.view.toggle_cursor_at(9),
        "a click inside 8..11 removes it"
    );
    assert_eq!(tab.view.extra_count(), 0);
    done(&ui, &project);
}

#[gtk::test]
fn copy_and_cut_join_every_selection_and_cut_is_one_undo_step() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "copy.txt", "one two one three one");
    tab.view.use_test_clipboard("");
    place(&tab, 0);
    tab.view.add_all_matches();
    assert_eq!(tab.view.extra_count(), 2);

    tab.view.emit_copy_clipboard();
    assert_eq!(tab.view.test_clipboard().as_deref(), Some("one\none\none"));
    assert_eq!(
        buffer_text(&tab),
        "one two one three one",
        "copy changes nothing"
    );

    tab.view.emit_cut_clipboard();
    assert_eq!(tab.view.test_clipboard().as_deref(), Some("one\none\none"));
    assert_eq!(buffer_text(&tab), " two  three ");

    assert!(
        tab.view.activate_action("text.undo", None).is_ok(),
        "the view's undo action"
    );
    assert_eq!(buffer_text(&tab), "one two one three one", "one undo");
    assert_eq!(tab.view.extra_count(), 0, "undo collapses");
    done(&ui, &project);
}

#[gtk::test]
fn paste_spreads_lines_over_matching_cursors_or_repeats_the_text() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "paste.txt", "a\nb\nc");
    place(&tab, 1);
    tab.view.toggle_cursor_at(3);
    tab.view.toggle_cursor_at(5);

    tab.view.use_test_clipboard("1\n2\n3\n");
    tab.view.emit_paste_clipboard();
    assert_eq!(buffer_text(&tab), "a1\nb2\nc3", "one line per cursor");
    assert_eq!(heads(&tab), vec![2, 5, 8], "each cursor after its piece");

    tab.view.use_test_clipboard("xy");
    tab.view.emit_paste_clipboard();
    assert_eq!(
        buffer_text(&tab),
        "a1xy\nb2xy\nc3xy",
        "the whole text at each"
    );

    assert!(tab.view.activate_action("text.undo", None).is_ok());
    assert_eq!(buffer_text(&tab), "a1\nb2\nc3", "one undo per paste");
    done(&ui, &project);
}

#[gtk::test]
fn paste_over_selections_replaces_each() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "over.txt", "foo bar foo");
    place(&tab, 0);
    tab.view.add_all_matches();
    tab.view.use_test_clipboard("A\nB\n");
    tab.view.emit_paste_clipboard();
    assert_eq!(buffer_text(&tab), "A bar B");
    settle(|| true);
    done(&ui, &project);
}

/// The brief's binding check, kept as a test: GtkTextView and GtkSourceView
/// 5.18 bind none of the M4c keys on the view itself (their class shortcuts
/// show up as the view's shortcut controllers), and smart Home/End is off, so
/// Home and End need no GtkSourceView step for the extras.
#[gtk::test]
fn the_view_binds_none_of_the_m4c_keys_and_smart_home_is_off() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "keys.txt", "x");
    assert_eq!(
        tab.view.smart_home_end(),
        sourceview5::SmartHomeEndType::Disabled
    );
    let mut triggers = Vec::new();
    let controllers = tab.view.observe_controllers();
    for index in 0..controllers.n_items() {
        let Some(controller) = controllers
            .item(index)
            .and_downcast::<gtk::ShortcutController>()
        else {
            continue;
        };
        for shortcut in 0..controller.n_items() {
            if let Some(trigger) = controller
                .item(shortcut)
                .and_downcast::<gtk::Shortcut>()
                .and_then(|shortcut| shortcut.trigger())
            {
                triggers.push(trigger.to_str().to_string());
            }
        }
    }
    assert!(
        triggers.iter().any(|trigger| trigger == "<Control>Left"),
        "the probe sees GtkTextView's own bindings ({} of them)",
        triggers.len()
    );
    for ours in ["<Control>d", "<Shift><Control>l", "<Control>u"] {
        assert!(
            !triggers.iter().any(|trigger| trigger == ours),
            "{ours} is bound on the view"
        );
    }
    done(&ui, &project);
}
