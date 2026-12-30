// SPDX-License-Identifier: GPL-3.0-or-later
//! Closing a tile, and closing the window under a dialog: neither may lose
//! text or take the app down.

use super::leak_tests::rest;
use super::render_tests::{done, open, run, save_as, window};
use super::tests::{button, settle, test_window_with_project};
use super::*;

/// The recovery copy of a document, as the next start would find it.
fn copy_of(doc: &Document) -> Option<String> {
    let copies = recovery_store().scan();
    let copy = copies.into_iter().find(|copy| copy.id == doc.recovery_id);
    copy.map(|copy| copy.text)
}

/// Type at the end, as one key after another.
fn type_text(tab: &Tab, text: &str) {
    for letter in text.chars() {
        let mut end = tab.buffer.end_iter();
        tab.buffer.insert(&mut end, &letter.to_string());
        rest(20);
    }
}

fn visible_dialog(ui: &EditorWindow) -> Option<adw::Dialog> {
    ui.gtk_window()
        .downcast_ref::<adw::ApplicationWindow>()
        .expect("the Gimbal title bar")
        .visible_dialog()
}

/// Settings, on screen over the window.
fn open_settings(ui: &Rc<EditorWindow>) {
    let dialog = crate::settings::show_on(ui, None);
    settle(|| dialog.is_mapped());
}

/// Press a button in the dialog that is on top.
#[track_caller]
fn answer(ui: &EditorWindow, name: &str) {
    settle(|| visible_dialog(ui).is_some_and(|dialog| dialog.is::<adw::AlertDialog>()));
    let dialog = visible_dialog(ui).expect("a question");
    button(dialog.upcast_ref(), name)
        .expect("the answer")
        .emit_clicked();
}

/// The window is gone, and nothing keeps it.
#[track_caller]
fn is_closed(ui: Rc<EditorWindow>, project: &Path) {
    let everything = Rc::downgrade(&ui);
    drop(ui);
    settle(|| everything.upgrade().is_none());
    let _ = std::fs::remove_dir_all(project);
}

/// The copy that a crash brings back was made by a timer that belonged to the
/// tile typed in last. With that tile closed there was no copy, and the next
/// key in the other tile crashed the app.
#[gtk::test]
fn a_closed_tile_leaves_the_text_its_recovery_copy() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "one.txt", "one\n");
    run(&ui, "split.show-in-new-tile");
    let other = ui.current_tab().expect("the new tile");
    assert!(!Rc::ptr_eq(&other, &tab) && Rc::ptr_eq(&other.doc, &tab.doc));
    type_text(&other, "ab");
    drop(other);
    run(&ui, "tab.close");
    assert_eq!(ui.tabs.borrow().len(), 1);

    // The last line break isn't part of the text in the editor.
    rest(2_300);
    assert_eq!(copy_of(&tab.doc).as_deref(), Some("oneab"));
    assert!(tab.snapshot.borrow().is_none(), "the timer is done");
    type_text(&tab, "cd");
    rest(2_300);
    assert_eq!(copy_of(&tab.doc).as_deref(), Some("oneabcd"));

    // Thrown away, it isn't brought back.
    forget_recovery(&tab);
    assert_eq!(copy_of(&tab.doc), None);
    done(&ui, &project);
}

/// One change, a paste say, had no copy until the next one. And a file that
/// was saved took the copy of whichever file showed.
#[gtk::test]
fn each_changed_file_has_a_copy_of_its_own() {
    let (ui, project) = window();
    let first = open(&ui, &project, "one.txt", "one\n");
    let second = open(&ui, &project, "two.txt", "two\n");
    for tab in [&first, &second] {
        tab.buffer.insert(&mut tab.buffer.end_iter(), " pasted");
    }
    rest(2_300);
    assert_eq!(copy_of(&first.doc).as_deref(), Some("one pasted"));
    assert_eq!(copy_of(&second.doc).as_deref(), Some("two pasted"));

    // The save of the first one ends while the second one shows.
    save_as(&ui, &first, &project.join("one.txt"));
    settle(|| !first.is_modified());
    assert_eq!(copy_of(&first.doc), None);
    assert_eq!(copy_of(&second.doc).as_deref(), Some("two pasted"));

    // Back to what is in the file.
    second.buffer.undo();
    settle(|| !second.is_modified());
    assert_eq!(copy_of(&second.doc), None);
    done(&ui, &project);
}

/// Only Settings closed, and the window was marked as closing. From then on
/// it closed without a question, whatever had been typed.
#[gtk::test]
fn the_last_tab_takes_settings_along() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    open_settings(&ui);
    run(&ui, "tab.close");
    is_closed(ui, &project);
}

/// The answer was given, so the window has to go, whatever lies under it.
#[gtk::test]
fn an_answer_over_settings_closes_the_window() {
    for (question, name) in [("tab.close", "Discard"), ("window", "Discard All")] {
        let (ui, project) = window();
        let tab = open(&ui, &project, "one.txt", "one\n");
        type_text(&tab, "x");
        ui.keep_copies();
        let id = tab.recovery_id.clone();
        assert!(copy_of(&tab.doc).is_some());
        drop(tab);
        open_settings(&ui);
        if question == "window" {
            // As Quit does.
            ui.request_close(Box::new(|| {}));
        } else {
            run(&ui, question);
        }
        answer(&ui, name);
        is_closed(ui, &project);
        // With one tab, the copy stayed, and the next start brought it back.
        let copies = recovery_store().scan();
        assert!(copies.iter().all(|copy| copy.id != id), "{name}");
    }
}

/// Logging out asks nothing, because the copies keep the text. Whatever was
/// typed in the last 2 seconds wasn't in them.
#[gtk::test]
fn the_end_of_the_session_keeps_the_last_words() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "one.txt", "one\n");
    type_text(&tab, "xy");
    assert_eq!(copy_of(&tab.doc), None);
    ui.keep_copies();
    assert_eq!(copy_of(&tab.doc).as_deref(), Some("onexy"));
    assert!(tab.snapshot.borrow().is_none());
    forget_recovery(&tab);
    done(&ui, &project);
}

fn two_changed_files(ui: &Rc<EditorWindow>, project: &Path) -> [Rc<Tab>; 2] {
    let first = open(ui, project, "one.txt", "one\n");
    let second = open(ui, project, "two.txt", "two\n");
    type_text(&first, "x");
    type_text(&second, "y");
    [first, second]
}

/// Type in the first file once it is saved, while the second one still is
/// being saved. GtkSourceView calls a text unmodified just before it's done.
fn type_while_saving([first, second]: &[Rc<Tab>; 2]) {
    settle(|| !second.is_modified());
    assert!(!first.is_modified());
    first.buffer.insert(&mut first.buffer.end_iter(), " more");
}

/// The question was gone by then, and the window closed without another one.
#[gtk::test]
fn text_typed_while_saving_is_asked_about() {
    let (ui, project) = window();
    let tabs = two_changed_files(&ui, &project);
    ui.gtk_window().close();
    answer(&ui, "Save All");
    type_while_saving(&tabs);
    answer(&ui, "Save All");
    drop(tabs);
    let one = project.join("one.txt");
    let everything = Rc::downgrade(&ui);
    drop(ui);
    settle(|| everything.upgrade().is_none());
    assert_eq!(std::fs::read_to_string(one).unwrap(), "onex more\n");
    let _ = std::fs::remove_dir_all(project);
}

/// The same question before a group, a project or the whole session goes.
#[gtk::test]
fn a_question_with_more_to_save_comes_again() {
    let (ui, project) = window();
    let tabs = two_changed_files(&ui, &project);
    let said = Rc::new(Cell::new(None));
    let heard = said.clone();
    ui.session_check(Box::new(move |go_on| heard.set(Some(go_on))));
    answer(&ui, "Save All");
    type_while_saving(&tabs);
    answer(&ui, "Cancel");
    settle(|| said.get().is_some());
    assert_eq!(said.get(), Some(false));
    assert!(tabs[0].is_modified());
    forget_recovery(&tabs[0]);
    done(&ui, &project);
}

fn another_window(ui: &Rc<EditorWindow>) -> Rc<EditorWindow> {
    let application = ui
        .gtk_window()
        .application()
        .and_then(|application| application.downcast::<adw::Application>().ok())
        .expect("the test application");
    let other = EditorWindow::new(&ui.state, &application);
    ui.state.register_window(&other);
    other.present();
    settle(|| other.gtk_window().is_mapped());
    other
}

/// One session is chosen twice, so the first window has two questions. The
/// answer to one closes the window, and that cancels the other. A cancelled
/// question used to let the old session be saved without its windows.
#[gtk::test]
fn a_session_switch_survives_a_second_question() {
    let (ui, project) = window();
    let state = ui.state.clone();
    let tab = open(&ui, &project, "one.txt", "one\n");
    type_text(&tab, "x");
    drop(tab);
    for _ in 0..2 {
        state.session_open("Other");
        // Whoever never answers mustn't stop the saving for good.
        assert!(!state.session_is_held());
        settle(|| visible_dialog(&ui).is_some());
        rest(50);
    }
    answer(&ui, "Discard All");
    is_closed(ui, &project);
    settle(|| state.session_name() == "Other");
    assert!(!state.session_is_held());
    for window in state.window_list() {
        window.gtk_window().close();
    }
}

/// It asked a window that was gone, where nobody could answer.
#[gtk::test]
fn a_session_switch_passes_over_a_closed_window() {
    let (ui, project) = window();
    let state = ui.state.clone();
    let other = another_window(&ui);
    for ui in [&ui, &other] {
        type_text(&ui.current_tab().expect("an empty tab"), "x");
    }
    state.session_open("Other");
    settle(|| visible_dialog(&ui).is_some());
    other.gtk_window().close();
    answer(&other, "Discard All");
    settle(|| !state.is_open(&other));
    answer(&ui, "Discard All");
    settle(|| state.session_name() == "Other");
    drop(other);
    is_closed(ui, &project);
    for window in state.window_list() {
        window.gtk_window().close();
    }
}

/// Cancel leaves everything as it was, and the next time it asks again.
#[gtk::test]
fn a_cancelled_question_is_asked_again() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "one.txt", "one\n");
    type_text(&tab, "x");
    for _ in 0..2 {
        ui.gtk_window().close();
        answer(&ui, "Cancel");
        settle(|| visible_dialog(&ui).is_none());
        assert!(ui.gtk_window().is_visible() && !ui.closing.get());
        assert!(tab.is_modified());
    }
    forget_recovery(&tab);
    done(&ui, &project);
}

/// Another session opens in place of this one, with Settings on screen.
#[gtk::test]
fn a_session_switch_closes_the_window_under_settings() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    open_settings(&ui);
    ui.finish_session_switch();
    is_closed(ui, &project);
}

/// Whatever keeps a window open, it isn't closing any more: the next ✕ has to
/// ask. GTK doesn't close a window that was never on screen.
#[gtk::test]
fn a_window_that_stays_open_still_asks() {
    let (ui, project) = test_window_with_project();
    ui.state.register_window(&ui);
    run(&ui, "tab.close");
    assert!(ui.state.is_open(&ui));
    assert!(!ui.closing.get(), "it isn't closing");
    ui.present();
    settle(|| ui.gtk_window().is_mapped());
    let tab = ui.current_tab().expect("the empty tab");
    type_text(&tab, "x");
    ui.gtk_window().close();
    answer(&ui, "Cancel");
    assert!(ui.gtk_window().is_visible());
    forget_recovery(&tab);
    done(&ui, &project);
}

/// With the desktop's title bar, Settings is a window of its own. It stayed
/// behind, and kept the closed window with it.
#[gtk::test]
fn settings_closes_with_a_window_that_has_the_desktops_title_bar() {
    // The Broadway display has no title bars, so Gimbal's own is used there.
    if !crate::title_bar::compositor_draws_title_bars() {
        return;
    }
    let (first, project) = window();
    first.state.set_title_bar("desktop");
    let application = first
        .gtk_window()
        .application()
        .and_then(|application| application.downcast::<adw::Application>().ok())
        .expect("the test application");
    let over = |window: &gtk::Window| {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|other| other.downcast::<gtk::Window>().ok())
            .find(|other| other.transient_for().as_ref() == Some(window))
    };
    // By its last tab, and by the title bar's own button.
    for by_button in [false, true] {
        let ui = EditorWindow::new(&first.state, &application);
        ui.state.register_window(&ui);
        ui.present();
        settle(|| ui.gtk_window().is_mapped());
        assert!(!ui.gtk_window().is::<adw::ApplicationWindow>());
        let prompt = if by_button {
            open_settings(&ui);
            None
        } else {
            // A question over the Sessions dialog, which has a window too.
            crate::session_picker::manage(&ui.state, &ui);
            let sessions = over(ui.gtk_window().upcast_ref()).expect("Sessions");
            settle(|| sessions.is_mapped());
            button(sessions.upcast_ref(), "New Session…")
                .expect("New Session")
                .emit_clicked();
            settle(|| over(&sessions).is_some_and(|prompt| prompt.is_mapped()));
            over(&sessions).map(|prompt| prompt.downgrade())
        };
        let dialog = over(ui.gtk_window().upcast_ref())
            .expect("the dialog")
            .downgrade();
        if by_button {
            ui.gtk_window().close();
        } else {
            // A command would go to the window that was active last.
            ui.close_focused_tile();
        }
        let everything = Rc::downgrade(&ui);
        drop(ui);
        settle(|| dialog.upgrade().is_none());
        if let Some(prompt) = prompt {
            settle(|| prompt.upgrade().is_none());
        }
        settle(|| everything.upgrade().is_none());
    }
    first.state.set_title_bar("gimbal");
    done(&first, &project);
}
