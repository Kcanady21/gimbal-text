// SPDX-License-Identifier: GPL-3.0-or-later
//! `markdown.render`: a Markdown file rendered in its own viewport. These run
//! a real WebKit page on the test display.

use super::*;
use crate::window::tests::{buffer_text, settle, test_window_with_project};

/// Headings on lines 1, 5, 9, … with a paragraph after each, long enough to
/// scroll in any test window.
fn long_markdown() -> String {
    (0..80)
        .map(|index| format!("# Heading {index}\n\nParagraph {index}.\n\n"))
        .collect()
}

fn open(ui: &Rc<EditorWindow>, project: &Path, name: &str, text: &str) -> Rc<Tab> {
    let path = project.join(name);
    std::fs::write(&path, text).expect("a scratch file");
    ui.open_path(&path);
    settle(|| {
        ui.current_path().as_deref() == Some(path.as_path())
            && ui.current_tab().is_some_and(|tab| tab.loaded.get())
    });
    ui.current_tab().expect("the loaded tab")
}

/// A mapped window, since a page is only made for a viewport on screen.
fn window() -> (Rc<EditorWindow>, PathBuf) {
    let (ui, project) = test_window_with_project();
    ui.state.register_window(&ui);
    ui.gtk_window().present();
    settle(|| ui.gtk_window().is_mapped());
    (ui, project)
}

fn done(ui: &Rc<EditorWindow>, project: &Path) {
    ui.gtk_window().destroy();
    let _ = std::fs::remove_dir_all(project);
}

fn run(ui: &Rc<EditorWindow>, command: &str) {
    ui.state.dispatch(Caller::Ui, Invocation::new(command));
}

fn page(tab: &Tab) -> Rc<PreviewTile> {
    tab.rendered.borrow().clone().expect("a rendered page")
}

fn wait_for_page(tab: &Tab) {
    settle(|| {
        tab.rendered
            .borrow()
            .as_ref()
            .is_some_and(|page| page.is_settled())
    });
}

/// The window as the next start brings it back, by way of the session file.
fn restarted(ui: &Rc<EditorWindow>, project: &Path) -> Rc<EditorWindow> {
    let file = project.join("session.toml");
    let session = gt_core::session::Session {
        focused_window: 0,
        windows: vec![ui.session_state()],
    };
    gt_core::session::save(&file, &session).expect("a saved session");
    let loaded = gt_core::session::load(&file, project, Path::exists);
    assert_eq!(loaded.missing_files, 0);
    let application = ui
        .gtk_window()
        .application()
        .and_then(|application| application.downcast::<adw::Application>().ok())
        .expect("the test application");
    let restored = EditorWindow::new_empty(&ui.state, &application);
    restored.gtk_window().present();
    restored.restore_session(&loaded.session.windows[0], 0);
    settle(|| restored.tabs.borrow().iter().all(|tab| tab.loaded.get()));
    restored
}

fn shows_editor(tab: &Tab) -> bool {
    tab.pane.visible_child().as_ref() == Some(tab.scroller.upcast_ref())
}

#[gtk::test]
fn the_toggle_swaps_the_page_into_the_same_viewport_and_back() {
    let (ui, project) = window();
    let text = long_markdown();
    let tab = open(&ui, &project, "notes.md", &text);
    // Straight after the load, before the editor has been laid out.
    assert_eq!(tab.top_line(), 1);
    tab.put_cursor(6, 3);
    let tabs = ui.tab_count();
    assert_eq!(ui.header_render_state(), Some(false));

    run(&ui, "markdown.render");
    wait_for_page(&tab);
    assert!(!shows_editor(&tab));
    assert_eq!(ui.tab_count(), tabs, "no tile or tab was added");
    assert!(ui.previews.borrow().is_empty());
    assert_eq!(ui.header_render_state(), Some(true));

    run(&ui, "markdown.render");
    assert!(shows_editor(&tab));
    assert!(tab.rendered.borrow().is_none(), "the page is gone");
    assert_eq!(ui.header_render_state(), Some(false));
    // The buffer keeps a file's final newline implicit.
    assert_eq!(format!("{}\n", buffer_text(&tab)), text);
    assert!(!tab.is_modified());
    assert_eq!(tab.cursor_place(), (6, 3), "the cursor stayed");
    done(&ui, &project);
}

#[gtk::test]
fn the_editor_returns_to_where_the_reader_scrolled() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    assert_eq!(page(&tab).line_to_return_to(), None, "nothing scrolled yet");

    page(&tab).scroll_to_line(101);
    settle(|| page(&tab).top_line() == 101);
    assert_eq!(page(&tab).line_to_return_to(), Some(101));
    run(&ui, "markdown.render");
    settle(|| tab.top_line() == 101);

    // And the page opens where the editor is.
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    assert_eq!(page(&tab).top_line(), 101);
    assert_eq!(page(&tab).line_to_return_to(), None);
    done(&ui, &project);
}

#[gtk::test]
fn an_edit_from_another_tile_keeps_the_readers_place() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "split.show-in-new-tile");
    let other = ui.current_tab().expect("the second view");
    assert_ne!(other.id, tab.id);
    assert!(Rc::ptr_eq(&other.doc, &tab.doc));

    run(&ui, "markdown.render");
    wait_for_page(&other);
    assert!(!shows_editor(&other));
    assert!(shows_editor(&tab), "the first tile keeps its source");
    page(&other).scroll_to_line(81);
    settle(|| page(&other).top_line() == 81);

    let mut end = tab.buffer.end_iter();
    tab.buffer.insert(&mut end, "one more line\n");
    settle(|| page(&other).is_loading());
    settle(|| !page(&other).is_loading());
    assert_eq!(page(&other).top_line(), 81);
    done(&ui, &project);
}

#[gtk::test]
fn a_command_that_needs_the_text_brings_the_source_back() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    for command in ["edit.find", "view.goto-line", "editor.add-cursor-below"] {
        if ui.find.is_open() {
            ui.find.close();
        }
        run(&ui, "markdown.render");
        wait_for_page(&tab);
        run(&ui, command);
        assert!(shows_editor(&tab), "{command}");
        assert!(!tab.is_rendered(), "{command}");
    }

    // A search result names a place in the text.
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    ui.open_match_at(&project.join("notes.md"), 9, 2, 9);
    assert!(shows_editor(&tab));
    assert_eq!(tab.selection_places(), Some((8, 2, 8, 9)));

    // Opening the file with no place in mind leaves the page up.
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    ui.open_path(&project.join("notes.md"));
    assert!(!shows_editor(&tab));
    done(&ui, &project);
}

#[gtk::test]
fn only_markdown_has_the_toggle() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "main.rs", "fn main() {}\n");
    assert_eq!(ui.header_render_state(), None);
    assert_eq!(ui.focused_render_state(), None);
    run(&ui, "markdown.render");
    assert!(shows_editor(&tab));
    assert!(!tab.is_rendered());
    done(&ui, &project);
}

#[gtk::test]
fn a_split_tile_carries_the_toggle_instead_of_the_header() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", "# Notes\n");
    assert_eq!(ui.header_render_state(), Some(false));
    run(&ui, "split.show-in-new-tile");
    assert_eq!(ui.header_render_state(), None);
    assert_eq!(ui.focused_render_state(), Some(false));

    // The first tile's button works on that tile, not the focused one.
    let other = ui.current_tab().expect("the second view");
    ui.toggle_tile_rendered(TabId::from_raw(tab.id));
    wait_for_page(&tab);
    assert!(!shows_editor(&tab));
    assert!(shows_editor(&other));
    done(&ui, &project);
}

#[gtk::test]
fn a_renamed_file_keeps_its_page_under_the_new_name() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    let (old, new) = (project.join("notes.md"), project.join("renamed.md"));
    std::fs::rename(&old, &new).expect("a rename");
    ui.renamed_path(&old, &new);
    wait_for_page(&tab);
    assert_eq!(page(&tab).source_path(), new);
    assert!(!shows_editor(&tab));
    done(&ui, &project);
}

#[gtk::test]
fn a_session_brings_the_page_back_at_its_line() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    let hidden = open(&ui, &project, "other.md", &long_markdown());
    hidden.pending_render.set(Some(5));
    let index = ui.index_of(&tab).expect("the first tab");
    ui.activate_tab(index);
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    page(&tab).scroll_to_line(121);
    settle(|| page(&tab).top_line() == 121);
    let saved = ui.session_state();
    let lines: Vec<Option<u32>> = saved
        .groups
        .iter()
        .flat_map(|group| &group.tabs)
        .filter(|tab| tab.file.is_some())
        .map(|tab| tab.rendered_line)
        .collect();
    assert_eq!(lines, [Some(121), Some(5)]);

    let (restored, spare) = window();
    let restored_ui = {
        let application = restored
            .gtk_window()
            .application()
            .and_then(|application| application.downcast::<adw::Application>().ok())
            .expect("the test application");
        EditorWindow::new_empty(&restored.state, &application)
    };
    restored_ui.gtk_window().present();
    restored_ui.restore_session(&saved, 0);
    let find = |name: &str| {
        let path = project.join(name);
        restored_ui
            .tabs
            .borrow()
            .iter()
            .find(|tab| tab.path.borrow().as_deref() == Some(path.as_path()))
            .cloned()
    };
    settle(|| find("notes.md").is_some() && find("other.md").is_some());
    let first = find("notes.md").expect("notes.md");
    let second = find("other.md").expect("other.md");
    wait_for_page(&first);
    assert_eq!(page(&first).top_line(), 121);
    assert!(
        second.rendered.borrow().is_none() && second.is_rendered(),
        "a hidden tab waits to be shown before it makes a page"
    );

    // Showing the tab makes its page.
    let index = restored_ui.index_of(&second).expect("the second tab");
    restored_ui.activate_tab(index);
    wait_for_page(&second);
    assert_eq!(page(&second).top_line(), 5);

    // Leaving a restored page goes to its line, not to the editor's top.
    let index = restored_ui.index_of(&first).expect("the first tab");
    restored_ui.activate_tab(index);
    restored_ui.show_current_source();
    settle(|| first.top_line() == 121);

    restored_ui.gtk_window().destroy();
    done(&restored, &spare);
    done(&ui, &project);
}

/// It forgot its file at the first restart, and was gone after the second.
#[gtk::test]
fn a_preview_beside_its_file_survives_every_restart() {
    let (ui, project) = window();
    open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.preview");
    let first = restarted(&ui, &project);
    let second = restarted(&first, &project);
    for window in [&ui, &first, &second] {
        let views = window.group_views();
        let split = views.iter().find(|view| view.split).expect("the group");
        let titles: Vec<&str> = split.tabs.iter().map(|tab| tab.title.as_str()).collect();
        assert_eq!(titles, ["notes.md", "Preview: notes.md"]);
        assert!(window.markdown_preview_open());
    }
    // The shortcut closes it, and doesn't open one more.
    second.toggle_markdown_preview();
    assert!(second.previews.borrow().is_empty());

    second.gtk_window().destroy();
    first.gtk_window().destroy();
    done(&ui, &project);
}
