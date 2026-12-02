// SPDX-License-Identifier: GPL-3.0-or-later
//! M4e: the rest of the editor with several cursors. Each test goes through
//! the path the feature uses in the app (the completion accept call, the view
//! vfuncs, the find bar's command, the view's actions), with copy and paste
//! in the view's test clipboard slot.

use super::*;
use crate::cursors::clear_block_clipboard;
use crate::window::tests::{buffer_text, open_cursor_scratch, settle, test_window_with_project};
use gtk::MovementStep;

fn place(tab: &Tab, offset: usize) {
    tab.buffer
        .place_cursor(&tab.buffer.iter_at_offset(offset as i32));
}

fn done(ui: &Rc<EditorWindow>, project: &Path) {
    clear_block_clipboard();
    ui.gtk_window().destroy();
    let _ = std::fs::remove_dir_all(project);
}

fn ranges(tab: &Tab) -> Vec<(usize, usize)> {
    tab.view
        .cursor_set()
        .selections()
        .iter()
        .map(|selection| (selection.start(), selection.end()))
        .collect()
}

fn range(start: (u32, u32), end: (u32, u32)) -> Range {
    Range::new(Position::new(start.0, start.1), Position::new(end.0, end.1))
}

// ----- 0. the right-click menu and the greyed Copy ---------------------------

#[gtk::test]
fn a_spell_checked_document_gets_the_editor_menu_with_spelling_added() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "notes.txt", "Hello wrold\n");
    if tab.spell.borrow().is_none() {
        crate::log!(
            "spell",
            "test: spelling is off for plain text here; nothing to check"
        );
        done(&ui, &project);
        return;
    }
    let extra = tab
        .view
        .extra_menu()
        .expect("the spelling items are the extra menu");
    let model = tab
        .spell
        .borrow()
        .as_ref()
        .map(|adapter| adapter.menu_model());
    assert_eq!(Some(extra), model.map(|model| model.upcast()));
    done(&ui, &project);
}

#[gtk::test]
fn copy_is_enabled_when_another_cursor_has_the_selection() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "grey.rs", "abcdef\nab\nabcdef\nab");
    tab.view.use_test_clipboard("");
    place(&tab, 3);
    ui.toggle_block_mode();
    for _ in 0..3 {
        tab.view
            .emit_move_cursor(MovementStep::DisplayLines, 1, true);
    }
    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, 2, true);
    // The head row is the short last line: the primary has no selection,
    // which is what GTK enables Copy and Cut from when its menu pops up.
    assert!(tab.buffer.selection_bounds().is_none());
    assert!(
        tab.view.enable_clipboard_actions_for_extras(),
        "another row has a selection, so Copy and Cut are enabled again"
    );
    assert!(tab.view.activate_action("clipboard.copy", None).is_ok());
    assert_eq!(tab.view.test_clipboard().as_deref(), Some("de\n\nde\n"));

    // A column of carets has nothing to copy, and one cursor is GTK's.
    tab.view
        .emit_move_cursor(MovementStep::LogicalPositions, -2, true);
    assert!(!tab.view.enable_clipboard_actions_for_extras());
    tab.view.collapse_cursors();
    assert!(!tab.view.enable_clipboard_actions_for_extras());
    done(&ui, &project);
}

// ----- 1. completion ------------------------------------------------------

#[gtk::test]
fn a_completion_goes_to_every_cursor_and_additional_edits_go_once() {
    let (ui, project) = test_window_with_project();
    let text = "pri\npri\nxx";
    let tab = open_cursor_scratch(&ui, &project, "complete.rs", text);
    place(&tab, 3);
    tab.view.toggle_cursor_at(7);
    tab.view.toggle_cursor_at(10);
    let item = CompletionItem {
        label: "println".into(),
        additional_text_edits: Some(vec![lsp_types::TextEdit::new(
            range((0, 0), (0, 0)),
            "use x;\n".into(),
        )]),
        ..Default::default()
    };
    ui.accept_completion(&tab, &item, range((0, 0), (0, 3)));
    assert_eq!(
        buffer_text(&tab),
        "use x;\nprintln\nprintln\nxxprintln",
        "the prefix replaced where it was typed, inserted where it wasn't; the import once"
    );
    assert_eq!(tab.view.cursor_count(), 3);
    tab.buffer.undo();
    assert_eq!(buffer_text(&tab), text, "one undo");
    done(&ui, &project);
}

#[gtk::test]
fn a_snippet_completion_collapses_first() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "snippet.rs", "pr\npr");
    place(&tab, 2);
    tab.view.toggle_cursor_at(5);
    let item = CompletionItem {
        label: "println".into(),
        insert_text: Some("println!($1)".into()),
        insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
        ..Default::default()
    };
    ui.accept_completion(&tab, &item, range((0, 0), (0, 2)));
    assert_eq!(
        tab.view.extra_count(),
        0,
        "snippets expand at the primary only"
    );
    assert!(buffer_text(&tab).starts_with("println!()"));
    assert!(
        buffer_text(&tab).ends_with("\npr"),
        "the extra's line is untouched"
    );
    done(&ui, &project);
}

#[gtk::test]
fn every_snippet_push_collapses_the_extras() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "push.rs", "a\nb");
    place(&tab, 1);
    tab.view.toggle_cursor_at(3);
    let snippet = sourceview5::Snippet::new_parsed("x$0").expect("a snippet");
    tab.view.push_snippet(&snippet, None);
    assert_eq!(tab.view.extra_count(), 0);
    assert_eq!(buffer_text(&tab), "ax\nb");
    done(&ui, &project);
}

#[gtk::test]
fn a_word_completion_replaces_the_typed_prefix_only_where_it_was_typed() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "words.txt", "pri\npri\nfoo");
    place(&tab, 3);
    tab.view.toggle_cursor_at(7);
    tab.view.toggle_cursor_at(11);
    tab.view.accept_word_at_all_cursors("pri", "println");
    assert_eq!(buffer_text(&tab), "println\nprintln\nfooprintln");
    done(&ui, &project);
}

// ----- 3. Return keeps each line's own indent --------------------------------

#[gtk::test]
fn return_gives_each_cursor_its_own_lines_indent() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "indent.rs", "    one\n\ttwo\nthree");
    tab.view.set_auto_indent(true);
    place(&tab, 7);
    tab.view.toggle_cursor_at(12);
    tab.view.toggle_cursor_at(18);
    tab.view.return_at_all_cursors();
    assert_eq!(
        buffer_text(&tab),
        "    one\n    \n\ttwo\n\t\nthree\n",
        "four spaces, a tab, and nothing at column 0"
    );
    assert!(tab.view.activate_action("text.undo", None).is_ok());
    assert_eq!(buffer_text(&tab), "    one\n\ttwo\nthree", "one undo");

    tab.view.set_auto_indent(false);
    place(&tab, 7);
    tab.view.toggle_cursor_at(12);
    tab.view.return_at_all_cursors();
    assert_eq!(
        buffer_text(&tab),
        "    one\n\n\ttwo\n\nthree",
        "no indent with auto-indent off"
    );
    done(&ui, &project);
}

// ----- 6. find and replace ------------------------------------------------

#[gtk::test]
fn find_select_all_puts_a_cursor_on_every_match_by_the_bars_options() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "find.txt", "foo1 Foo2 foo3 bar");
    ui.open_find(false);
    ui.find.set_search_text_for_test("foo[0-9]");
    ui.toggle_search_pref("edit.find-regex");
    settle(|| true);
    ui.find_select_all();
    let found = ranges(&tab);
    let case_on = ui.search_prefs.borrow().case_sensitive;
    if case_on {
        assert_eq!(found, vec![(0, 4), (10, 14)]);
    } else {
        assert_eq!(found, vec![(0, 4), (5, 9), (10, 14)]);
    }
    tab.view.type_at_all_cursors("x");
    let typed = buffer_text(&tab);
    assert!(
        typed.starts_with("x "),
        "typing replaced every match ({typed:?})"
    );

    // Find next with extras collapses first.
    place(&tab, 0);
    tab.view.toggle_cursor_at(3);
    ui.find_next(true);
    assert_eq!(tab.view.extra_count(), 0);
    done(&ui, &project);
}

#[gtk::test]
fn replace_all_is_one_undo_step() {
    let (ui, project) = test_window_with_project();
    let text = "a b a b a";
    let tab = open_cursor_scratch(&ui, &project, "replace.txt", text);
    ui.open_find(true);
    ui.find.set_search_text_for_test("a");
    ui.find.set_replacement_for_test("zz");
    settle(|| true);
    assert_eq!(ui.replace_all(), 3);
    assert_eq!(buffer_text(&tab), "zz b zz b zz");
    tab.buffer.undo();
    assert_eq!(buffer_text(&tab), text, "one undo restores every match");
    done(&ui, &project);
}

// ----- 7. Vim mode ----------------------------------------------------------

#[gtk::test]
fn vim_mode_refuses_every_way_to_add_cursors() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "vim.txt", "foo foo foo\nfoo");
    ui.set_vim_mode(true);
    place(&tab, 1);
    ui.add_cursor_line(true);
    ui.add_next_match();
    ui.add_next_match();
    ui.add_all_matches();
    ui.toggle_block_mode();
    ui.open_find(false);
    ui.find.set_search_text_for_test("foo");
    settle(|| true);
    ui.find_select_all();
    assert_eq!(tab.view.cursor_count(), 1, "no extra cursors in Vim mode");
    assert!(!tab.view.block_mode());
    ui.set_vim_mode(false);
    done(&ui, &project);
}

// ----- 8. read-only files ---------------------------------------------------

#[gtk::test]
fn a_read_only_view_takes_no_completion_and_no_paste_at_the_extras() {
    let (ui, project) = test_window_with_project();
    let text = "pri\npri";
    let tab = open_cursor_scratch(&ui, &project, "ro.rs", text);
    tab.view.set_editable(false);
    place(&tab, 3);
    tab.view.toggle_cursor_at(7);
    let item = CompletionItem {
        label: "println".into(),
        ..Default::default()
    };
    ui.accept_completion(&tab, &item, range((0, 0), (0, 3)));
    tab.view.apply_completion_at_extras("pri", "", "println");
    tab.view.use_test_clipboard("a\nb");
    tab.view.emit_paste_clipboard();
    tab.view.delete_at_all_cursors();
    assert_eq!(buffer_text(&tab), text);
    // Cursors themselves are fine in a read-only view (for copying).
    assert_eq!(tab.view.cursor_count(), 2);
    done(&ui, &project);
}

// ----- 9. second views ------------------------------------------------------

#[gtk::test]
fn a_second_views_cursors_move_with_the_first_views_typing_and_never_replay_it() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "two.txt", "aaa\nbbb\nccc");
    let second = ui.make_view(tab.doc.clone());
    // The views share the buffer's insert mark, which the load left at the
    // end; put it at the start so B's extra at the end is an extra.
    place(&tab, 0);
    // View B: two extras at the ends of lines 2 and 3.
    second.view.toggle_cursor_at(7);
    second.view.toggle_cursor_at(11);
    // View A: three cursors at the line starts, then typing.
    place(&tab, 0);
    tab.view.toggle_cursor_at(4);
    tab.view.toggle_cursor_at(8);
    tab.view.type_at_all_cursors("x");
    assert_eq!(
        buffer_text(&tab),
        "xaaa\nxbbb\nxccc",
        "typed once per A cursor"
    );
    let heads: Vec<usize> = second
        .view
        .cursor_set()
        .extras()
        .map(|selection| selection.head)
        .collect();
    assert_eq!(
        heads,
        vec![9, 14],
        "B's extras moved with the inserted text"
    );
    done(&ui, &project);
}

#[gtk::test]
fn a_session_with_extras_in_two_views_saves_and_restores() {
    let (ui, project) = test_window_with_project();
    let tab = open_cursor_scratch(&ui, &project, "session.txt", "one\ntwo\nthree");
    let second = ui.make_view(tab.doc.clone());
    tab.view.toggle_cursor_at(4);
    second.view.toggle_cursor_at(8);
    let saved = ui.session_state();
    assert!(!saved.groups.is_empty(), "the session state was built");
    // Restoring it into a fresh window opens the document with one cursor.
    let (other, other_project) = test_window_with_project();
    other.restore_session(&saved, 0);
    settle(|| other.current_tab().is_some_and(|tab| tab.loaded.get()));
    let restored = other.current_tab().expect("the restored tab");
    assert_eq!(
        restored.view.cursor_count(),
        1,
        "sessions keep the primary only"
    );
    done(&other, &other_project);
    done(&ui, &project);
}
