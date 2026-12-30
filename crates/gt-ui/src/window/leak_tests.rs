// SPDX-License-Identifier: GPL-3.0-or-later
//! What is closed has to be freed. Each test holds something weakly, closes
//! it, and waits for it to go.
//!
//! A leak here is always the same mistake: a handler on a widget holds that
//! widget, or something it is in, strongly. Then neither can go.

use super::render_tests::{done, long_markdown, open, page, preview, run, save_as, wait_for_page};
use super::tests::{button, fake_server_path, menu_on, settle};
use super::*;
use webkit6::prelude::*;

fn window() -> (Rc<EditorWindow>, PathBuf) {
    super::render_tests::window()
}

/// Wait until nothing holds it any more.
#[track_caller]
fn frees<T: IsA<glib::Object>>(weak: &glib::WeakRef<T>) {
    settle(|| weak.upgrade().is_none());
}

/// Let the main loop run for a while.
pub(super) fn rest(milliseconds: u64) {
    let until = std::time::Instant::now() + Duration::from_millis(milliseconds);
    settle(|| std::time::Instant::now() > until);
}

fn popover_in(view: &impl IsA<gtk::Widget>, class: &str) -> Option<gtk::Widget> {
    let mut child = view.first_child();
    while let Some(current) = child {
        if current.has_css_class(class) {
            return Some(current);
        }
        child = current.next_sibling();
    }
    None
}

/// Close the menu that is open on `anchor`, by its own way out.
#[track_caller]
fn closed_menu(anchor: &impl IsA<gtk::Widget>) -> glib::WeakRef<gtk::Popover> {
    let menu = menu_on(anchor.upcast_ref());
    menu.popdown();
    menu.downgrade()
}

/// Close the window as its ✕ does, and wait until all of it is gone.
/// `destroy` would skip `close-request`, where the app lets go of it.
#[track_caller]
fn close_and_free(ui: Rc<EditorWindow>, project: &Path) {
    let everything = Rc::downgrade(&ui);
    let header = Rc::downgrade(&ui.header);
    let window = ui.gtk_window().downgrade();
    let views: Vec<_> = ui
        .tabs
        .borrow()
        .iter()
        .map(|tab| (tab.view.downgrade(), tab.buffer.downgrade()))
        .collect();
    ui.gtk_window().close();
    drop(ui);
    settle(|| everything.upgrade().is_none());
    settle(|| header.upgrade().is_none());
    frees(&window);
    for (view, buffer) in &views {
        frees(view);
        frees(buffer);
    }
    let _ = std::fs::remove_dir_all(project);
}

fn pill(ui: &EditorWindow) -> gtk::Widget {
    let window: gtk::Widget = ui.gtk_window().clone().upcast();
    let close = button(&window, "Close Tab").expect("a pill's ✕");
    close.parent().expect("the pill")
}

/// `widget` and all it holds. One button can stay on its own.
fn everything_in(widget: &gtk::Widget, out: &mut Vec<glib::WeakRef<gtk::Widget>>) {
    out.push(widget.downgrade());
    let mut child = widget.first_child();
    while let Some(current) = child {
        everything_in(&current, out);
        child = current.next_sibling();
    }
}

fn view_id(tab: &Tab) -> TabId {
    TabId::from_raw(tab.id)
}

fn is_open(ui: &EditorWindow, name: &str) -> bool {
    let tabs = ui.tabs.borrow();
    tabs.iter().any(|tab| *tab.name.borrow() == name)
}

// ----- windows ------------------------------------------------------------

#[gtk::test]
fn a_closed_window_is_freed() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    open(&ui, &project, "two.txt", "two\n");
    close_and_free(ui, &project);
}

#[gtk::test]
fn a_closed_window_is_freed_after_its_menu_was_open() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    let window: gtk::Widget = ui.gtk_window().clone().upcast();
    let burger = button(&window, "Menu").expect("the ☰ button");
    burger.emit_clicked();
    frees(&closed_menu(&burger));
    drop((burger, window));
    close_and_free(ui, &project);
}

#[gtk::test]
fn a_closed_window_is_freed_after_settings_were_open() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    let dialog = crate::settings::show_on(&ui, Some("shortcuts"));
    settle(|| dialog.is_mapped());
    let mut parts = Vec::new();
    everything_in(dialog.upcast_ref(), &mut parts);
    assert!(parts.len() > 500, "{} widgets", parts.len());
    dialog.force_close();
    drop(dialog);
    for part in &parts {
        frees(part);
    }
    close_and_free(ui, &project);
}

// ----- menus and popovers -------------------------------------------------

/// They stayed on the first editor they were shown over, so they appeared
/// over the wrong one from then on.
#[gtk::test]
fn hover_and_signature_help_come_off_the_editor() {
    let (ui, project) = window();
    let hidden = open(&ui, &project, "one.txt", "one\n");
    let first = open(&ui, &project, "two.txt", "two\n");
    run(&ui, "split.show-in-new-tile");
    let second = ui.current_tab().expect("the new tile");
    settle(|| first.view.is_mapped() && second.view.is_mapped());
    let at = gdk::Rectangle::new(1, 1, 10, 10);
    for class in ["gl-hover", "gl-signature"] {
        let show = |tab: &Tab| match class {
            "gl-hover" => ui.hover.show(tab.view.upcast_ref(), at, "text"),
            _ => ui
                .signature_popover
                .show(tab.view.upcast_ref(), at, "text", ""),
        };
        show(&first);
        assert!(popover_in(&first.view, class).is_some());
        // Straight to another editor, without closing it in between.
        show(&second);
        assert!(popover_in(&first.view, class).is_none(), "{class} moved");
        assert!(popover_in(&second.view, class).is_some(), "{class} moved");
        ui.hide_hover();
        ui.hide_signature();
        assert!(popover_in(&second.view, class).is_none(), "{class} is off");
        // An answer that comes too late crashed here.
        show(&hidden);
        assert!(popover_in(&hidden.view, class).is_none(), "{class} is late");
    }
    done(&ui, &project);
}

/// GTK's text view never finished going while a popover hung on it: the app
/// froze and filled its log.
#[gtk::test]
fn an_editor_goes_with_a_popover_open_over_it() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    let tab = open(&ui, &project, "two.txt", "two\n");
    let popover = gtk::Popover::new();
    crate::popover::hang_on(&popover, &tab.view);
    popover.popup();
    ui.open_goto_line();
    let at = gdk::Rectangle::new(1, 1, 10, 10);
    ui.hover.show(tab.view.upcast_ref(), at, "text");
    ui.signature_popover
        .show(tab.view.upcast_ref(), at, "text", "");
    let (view, buffer) = (tab.view.downgrade(), tab.buffer.downgrade());
    drop(tab);
    run(&ui, "tab.close-discard");
    frees(&view);
    frees(&buffer);
    assert!(popover.parent().is_none());
    close_and_free(ui, &project);
}

#[gtk::test]
fn go_to_line_lets_go_of_the_document() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    let tab = open(&ui, &project, "two.txt", "1\n2\n3\n");
    ui.open_goto_line();
    let menu = menu_on(tab.view.upcast_ref());
    let entry = menu.child().and_downcast::<gtk::Entry>().expect("an entry");
    entry.set_text("3");
    entry.emit_activate();
    let weak = menu.downgrade();
    drop((menu, entry));
    frees(&weak);
    let cursor = tab.buffer.iter_at_offset(tab.buffer.cursor_position());
    assert_eq!(cursor.line(), 2, "it still goes there");
    let buffer = tab.buffer.downgrade();
    drop(tab);
    run(&ui, "tab.close-discard");
    frees(&buffer);
    done(&ui, &project);
}

#[gtk::test]
fn right_click_menus_are_freed_when_they_close() {
    let (ui, project) = window();
    // Another pill, for the menu's "Add to Group".
    open(&ui, &project, "other.txt", "other\n");
    let tab = open(&ui, &project, "one.md", "# One\n");
    let id = view_id(&tab);
    // The pill as it is now: a refresh makes another one.
    let anchor = |name: &str| {
        let window: gtk::Widget = ui.gtk_window().clone().upcast();
        let pill = || button(&window, name).and_then(|close| close.parent());
        settle(|| pill().is_some_and(|pill| pill.is_mapped()));
        pill().expect("the pill")
    };

    let pill = anchor("Close Tab");
    ui.pill_menu(0, &pill, 1.0, 1.0);
    frees(&closed_menu(&pill));

    // A split has the longer menu, with Rename….
    run(&ui, "split.show-in-new-tile");
    let pill = anchor("Close Group");
    ui.pill_menu(1, &pill, 1.0, 1.0);
    frees(&closed_menu(&pill));
    let pill = anchor("Close Group");
    ui.rename_pill(1, &pill);
    frees(&closed_menu(&pill));
    let pill = anchor("Close Group");
    ui.tile_menu(id, &pill, 1.0, 1.0);
    frees(&closed_menu(&pill));

    // One that a refresh has replaced takes no menu. GTK crashed on it.
    ui.header.refresh(&ui);
    ui.tile_menu(id, &pill, 1.0, 1.0);
    assert!(popover_in(&pill, "background").is_none());
    done(&ui, &project);
}

/// The header makes its pills again all the time, also under an open menu.
#[gtk::test]
fn a_menu_closes_with_the_pill_it_hangs_on() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    let anchor = pill(&ui);
    ui.pill_menu(0, &anchor, 1.0, 1.0);
    let menu = menu_on(&anchor);
    let (menu_gone, anchor_gone) = (menu.downgrade(), anchor.downgrade());
    ui.header.refresh(&ui);
    drop(anchor);
    frees(&anchor_gone);
    assert!(menu.parent().is_none() && !menu.is_visible());
    drop(menu);
    frees(&menu_gone);
    done(&ui, &project);
}

#[gtk::test]
fn the_sessions_dialog_is_freed() {
    let (ui, project) = window();
    crate::session_picker::manage(&ui.state, &ui);
    let window = ui
        .gtk_window()
        .downcast_ref::<adw::ApplicationWindow>()
        .expect("an Adwaita window")
        .clone();
    let dialog = window.visible_dialog().expect("the picker");
    let weak = dialog.downgrade();
    dialog.force_close();
    drop((dialog, window));
    frees(&weak);
    done(&ui, &project);
}

/// Every switch, edit and save makes the pills again. The old ones stayed.
#[gtk::test]
fn old_pills_are_freed() {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    open(&ui, &project, "two.txt", "two\n");
    let old = pill(&ui).downgrade();
    ui.header.refresh(&ui);
    frees(&old);

    // Too many for the header: one pill with a list.
    for _ in 0..60 {
        ui.new_tab();
    }
    let window: gtk::Widget = ui.gtk_window().clone().upcast();
    settle(|| with_class(&window, "accordion").is_some());
    let accordion = with_class(&window, "accordion").expect("the list's pill");
    let (pill, popover) = (accordion.downgrade(), popover_of(&accordion).downgrade());
    drop(accordion);
    ui.header.refresh(&ui);
    frees(&pill);
    frees(&popover);
    drop(window);
    done(&ui, &project);
}

fn with_class(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if widget.has_css_class(class) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = with_class(&current, class) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn popover_of(anchor: &gtk::Widget) -> gtk::Popover {
    let mut child = anchor.first_child();
    while let Some(current) = child {
        if let Some(popover) = current.downcast_ref::<gtk::Popover>() {
            return popover.clone();
        }
        child = current.next_sibling();
    }
    panic!("nothing hangs there");
}

// ----- the sidebar --------------------------------------------------------

/// The expander buttons of the file tree's rows, and the rows.
fn tree_rows(ui: &EditorWindow) -> Vec<(gtk::Button, gtk::Widget)> {
    fn walk(widget: &gtk::Widget, out: &mut Vec<(gtk::Button, gtk::Widget)>) {
        let mut child = widget.first_child();
        while let Some(current) = child {
            let controllers = current.observe_controllers();
            let right_click = (0..controllers.n_items())
                .filter_map(|index| controllers.item(index))
                .filter_map(|object| object.downcast::<gtk::GestureClick>().ok())
                .any(|click| click.button() == 3);
            if right_click
                && current.is_mapped()
                && let Some(expander) = current.first_child().and_downcast::<gtk::Button>()
            {
                out.push((expander, current.clone()));
            }
            walk(&current, out);
            child = current.next_sibling();
        }
    }
    let mut out = Vec::new();
    walk(ui.sidebar.widget().upcast_ref(), &mut out);
    out
}

#[gtk::test]
fn file_tree_rows_and_their_menus_are_freed() {
    let (ui, project) = window();
    std::fs::create_dir_all(project.join("folder")).expect("a folder");
    std::fs::write(project.join("one.txt"), "one\n").expect("a file");
    ui.close_project();
    ui.open_project(&project);
    settle(|| tree_rows(&ui).len() >= 2);

    let row = tree_rows(&ui).remove(0).1;
    let controllers = row.observe_controllers();
    let click = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|object| object.downcast::<gtk::GestureClick>().ok())
        .find(|click| click.button() == 3)
        .expect("a right click");
    click.emit_by_name::<()>("pressed", &[&1i32, &1.0f64, &1.0f64]);
    frees(&closed_menu(&row));
    drop((controllers, click, row));

    let expanders: Vec<_> = tree_rows(&ui)
        .into_iter()
        .map(|(expander, _)| expander.downgrade())
        .collect();
    ui.close_project();
    for expander in &expanders {
        frees(expander);
    }
    done(&ui, &project);
}

// ----- tiles --------------------------------------------------------------

/// The document's buffer is shared, so a closed tile went on listening to it
/// for as long as another tile showed the file.
#[gtk::test]
fn a_closed_tile_stops_listening() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "one.txt", "one\n");
    let split_and_back = || {
        run(&ui, "split.show-in-new-tile");
        assert_eq!(ui.tabs.borrow().len(), 2);
        run(&ui, "tab.close");
        assert_eq!(ui.tabs.borrow().len(), 1);
    };
    // Every handler that is left holds the window weakly.
    let handlers = || (Rc::weak_count(&ui), Rc::weak_count(&tab.doc));
    rest(300);
    let before = handlers();
    for _ in 0..5 {
        split_and_back();
    }
    settle(|| {
        let now = handlers();
        now.0 <= before.0 && now.1 <= before.1
    });
    done(&ui, &project);
}

/// The same for what the multi-cursor editor listens for.
#[gtk::test]
fn a_closed_editor_takes_its_cursors_off_the_text() {
    let buffer = sourceview5::Buffer::new(None);
    let listened_to = |name: &str| {
        let signal = glib::subclass::SignalId::lookup(name, buffer.type_()).expect("a signal");
        glib::signal::signal_has_handler_pending(&buffer, signal, None, true)
    };
    let alone: Vec<bool> = ["undo", "redo"].map(listened_to).to_vec();
    let view = crate::cursors::GimbalView::with_buffer(&buffer);
    assert!(listened_to("undo") && listened_to("redo"));
    buffer.set_text("one two\n");
    view.toggle_cursor_at(3);
    view.toggle_cursor_at(5);
    let marks = || {
        [3, 5].map(|offset| {
            let marks = buffer.iter_at_offset(offset).marks();
            marks.iter().filter(|mark| mark.name().is_none()).count()
        })
    };
    assert_eq!(marks(), [2, 2], "two marks for each extra cursor");
    drop(view);
    assert_eq!(["undo", "redo"].map(listened_to).to_vec(), alone);
    assert_eq!(marks(), [0, 0], "they stayed in the text");
}

/// The words of a text can be registered with one provider only, and each
/// view had its own: the second view never got any suggestions, and closing
/// the first took them from the other.
#[gtk::test]
fn every_view_suggests_the_words_of_its_text() {
    let (ui, project) = window();
    let first = open(&ui, &project, "one.txt", "wordlike wonder\n");
    run(&ui, "split.show-in-new-tile");
    let second = ui.current_tab().expect("the new tile");
    let words = |tab: &Tab| tab.words_provider.borrow().clone().expect("words");
    assert_eq!(words(&first), words(&second));
    let shared = words(&first).downgrade();
    ui.focus_view(view_id(&first));
    drop(first);
    run(&ui, "tab.close");
    assert_eq!(Some(words(&second)), shared.upgrade());
    drop(second);
    close_and_free(ui, &project);
    frees(&shared);
}

/// A file that turns out to be read-only isn't searched for words.
#[gtk::test]
fn the_last_view_ends_the_search_for_words() {
    let (ui, project) = window();
    let first = open(&ui, &project, "one.txt", "wordlike wonder\n");
    run(&ui, "split.show-in-new-tile");
    let second = ui.current_tab().expect("the new tile");
    let words = || first.doc.words.borrow().is_some();
    for (tab, still) in [(&first, true), (&second, false)] {
        tab.view.set_editable(false);
        ui.apply_word_completion(tab);
        assert_eq!(words(), still);
    }
    second.view.set_editable(true);
    ui.apply_word_completion(&second);
    assert!(words());
    drop((first, second));
    done(&ui, &project);
}

/// A diagnostic on a blank line was never taken off again.
#[gtk::test]
fn diagnostics_leave_no_tags_behind() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "one.txt", "\nsecond line\n");
    let before = tab.buffer.tag_table().size();
    let blank = serde_json::from_value(serde_json::json!({
        "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
        "message": "nothing here",
    }))
    .expect("a diagnostic");
    let mapped = crate::diagnostics::map(&tab.buffer, &blank).expect("mapped");
    assert_eq!((mapped.line, mapped.start, mapped.end), (0, 0, 0));
    tab.doc.lsp.borrow_mut().diagnostics = vec![mapped];
    for _ in 0..3 {
        ui.draw_lsp_diagnostics(&tab.doc);
        assert_eq!(tab.buffer.tag_table().size(), before + 1);
    }
    ui.clear_lsp_diagnostics(&tab.doc);
    assert_eq!(tab.buffer.tag_table().size(), before);
    done(&ui, &project);
}

// ----- previews -----------------------------------------------------------

/// Two pills: `notes.md` with its preview alone in the second one.
fn lone_preview() -> (Rc<EditorWindow>, PathBuf, Rc<Tab>, TabId) {
    let (ui, project) = window();
    open(&ui, &project, "one.txt", "one\n");
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.preview");
    ui.state.dispatch(
        Caller::Ui,
        Invocation::new("group.add-tab").arg("index", 0i64),
    );
    let id = TabId::from_raw(preview(&ui).id());
    let alone = |window: &workspace::Window| {
        window
            .group_of(id)
            .is_some_and(|group| group.tabs.len() == 1)
    };
    assert_eq!(ui.model(alone), Some(true));
    (ui, project, tab, id)
}

fn show_lone_preview(ui: &Rc<EditorWindow>, id: TabId) {
    let index = ui
        .model(|window| window.pill_index(window.group_of(id)?.id))
        .flatten()
        .expect("its pill");
    ui.pill_clicked(index, false, false);
    let shown = preview(ui);
    settle(|| shown.web().is_mapped());
    let web: gtk::Widget = shown.web().upcast();
    settle(|| GtkWindowExt::focus(ui.gtk_window()).as_ref() == Some(&web));
    assert!(ui.split_view.borrow().is_none());
}

#[gtk::test]
fn a_preview_alone_in_its_pill_shows_and_closes() {
    let (ui, project, tab, id) = lone_preview();
    show_lone_preview(&ui, id);
    settle(|| !preview(&ui).is_loading());
    let web = preview(&ui).web().downgrade();
    // This closed the first document instead.
    run(&ui, "group.close");
    assert!(ui.previews.borrow().is_empty());
    frees(&web);
    assert!(is_open(&ui, "one.txt") && is_open(&ui, "notes.md"));
    assert_eq!(ui.group_count(), 1);
    drop(tab);
    done(&ui, &project);
}

/// This threw away the first document's unsaved text.
#[gtk::test]
fn discarding_a_lone_preview_leaves_the_documents_alone() {
    let (ui, project, tab, id) = lone_preview();
    show_lone_preview(&ui, id);
    run(&ui, "tab.close-discard");
    assert!(ui.previews.borrow().is_empty());
    assert!(is_open(&ui, "one.txt") && is_open(&ui, "notes.md"));
    drop(tab);
    done(&ui, &project);
}

#[gtk::test]
fn a_lone_preview_goes_with_its_document() {
    let (ui, project, tab, _) = lone_preview();
    // Closing the document's tile.
    ui.focus_view(view_id(&tab));
    let web = preview(&ui).web().downgrade();
    drop(tab);
    run(&ui, "tab.close");
    assert!(ui.previews.borrow().is_empty());
    frees(&web);
    assert_eq!(ui.group_count(), 1);
    assert_eq!(
        ui.current_tab().map(|tab| tab.name.borrow().clone()),
        Some("one.txt".to_string())
    );
    done(&ui, &project);
}

/// Text commands work on the file, so it has to come up first. GTK crashed
/// on the popover of Go to Line over an editor that wasn't in the window.
#[gtk::test]
fn a_text_command_on_a_lone_preview_shows_the_file() {
    let (ui, project, tab, id) = lone_preview();
    show_lone_preview(&ui, id);
    assert!(!tab.view.is_mapped());
    run(&ui, "view.goto-line");
    assert_eq!(ui.focused_tab_id(), Some(view_id(&tab)));
    assert!(tab.view.is_mapped());
    frees(&closed_menu(&tab.view));
    // Asked directly while the editor is out of sight, it does nothing.
    show_lone_preview(&ui, id);
    ui.open_goto_line();
    assert!(popover_in(&tab.view, "background").is_none());
    drop(tab);
    done(&ui, &project);
}

/// Two previews in one pill, without an editor. Close Group did nothing.
#[gtk::test]
fn a_group_of_previews_closes() {
    let (ui, project, tab, id) = lone_preview();
    // A file opened into a split doesn't take the focus.
    let path = project.join("other.md");
    std::fs::write(&path, "# Other\n").expect("a scratch file");
    ui.open_path(&path);
    let opened = || {
        let index = ui.existing_view_for(&path)?;
        let tab = ui.tabs.borrow().get(index).cloned()?;
        tab.loaded.get().then_some(tab)
    };
    settle(|| opened().is_some());
    let other = opened().expect("the other file");
    ui.focus_view(view_id(&other));
    run(&ui, "markdown.preview");
    let second = ui
        .previews
        .borrow()
        .iter()
        .map(|preview| TabId::from_raw(preview.id()))
        .find(|preview| *preview != id)
        .expect("the second preview");
    let index = ui
        .model(|window| window.pill_index(window.group_of(id)?.id))
        .flatten()
        .expect("the first preview's pill");
    ui.focus_view(second);
    ui.state.dispatch(
        Caller::Ui,
        Invocation::new("group.add-tab").arg("index", index as i64),
    );
    ui.focus_view(id);
    let together = |window: &workspace::Window| window.group_of(id) == window.group_of(second);
    assert_eq!(ui.model(together), Some(true));
    ui.close_focused_group_now();
    assert!(ui.previews.borrow().is_empty());
    assert_eq!(ui.tabs.borrow().len(), 3, "the documents stay");
    drop((tab, other));
    done(&ui, &project);
}

/// The whole group closed at once, with the preview in another pill.
#[gtk::test]
fn a_lone_preview_goes_with_its_documents_group() {
    let (ui, project, tab, _) = lone_preview();
    ui.new_tab();
    ui.focus_view(view_id(&tab));
    drop(tab);
    ui.close_focused_group_now();
    assert!(ui.previews.borrow().is_empty());
    assert_eq!((ui.group_count(), ui.tabs.borrow().len()), (1, 1));
    done(&ui, &project);
}

/// Closing it from elsewhere doesn't take the reader away.
#[gtk::test]
fn closing_a_lone_preview_from_another_tab_keeps_the_focus() {
    let (ui, project, tab, id) = lone_preview();
    ui.focus_view(view_id(&tab));
    ui.close_view(id);
    assert!(ui.previews.borrow().is_empty());
    assert_eq!(ui.focused_tab_id(), Some(view_id(&tab)));
    done(&ui, &project);
}

/// Counts the pages whose WebKit process has ended.
fn watch_end(page: &PreviewTile, ended: &Rc<Cell<u32>>) {
    let ended = ended.clone();
    page.web()
        .connect_web_process_terminated(move |_, _| ended.set(ended.get() + 1));
}

/// A page's WebView, held weakly.
fn view_of(page: &PreviewTile) -> glib::WeakRef<webkit6::WebView> {
    page.web().downgrade()
}

#[gtk::test]
fn a_page_lets_go_of_its_web_process() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());

    // Back to the source.
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    let toggled = view_of(&page(&tab));
    run(&ui, "markdown.render");
    settle(|| toggled.upgrade().is_none());
    assert!(
        toggled.upgrade().is_none(),
        "the source is back, the page stays"
    );

    // The preview beside the file.
    run(&ui, "markdown.preview");
    settle(|| preview(&ui).web().is_mapped() && !preview(&ui).web().is_loading());
    let beside = view_of(&preview(&ui));
    run(&ui, "markdown.preview");
    settle(|| beside.upgrade().is_none());
    assert!(
        beside.upgrade().is_none(),
        "the preview is closed, its page stays"
    );

    // The tab closed with its page showing, while another one stays.
    open(&ui, &project, "other.md", "# Other\n");
    ui.open_path(&project.join("notes.md"));
    settle(|| {
        ui.current_tab()
            .is_some_and(|current| Rc::ptr_eq(&current, &tab))
    });
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    let closed = view_of(&page(&tab));
    drop(tab);
    run(&ui, "tab.close-discard");
    settle(|| closed.upgrade().is_none());
    assert!(
        closed.upgrade().is_none(),
        "the tab is closed, its page stays"
    );
    done(&ui, &project);
}

#[gtk::test]
fn a_closed_window_ends_its_pages() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    run(&ui, "markdown.preview");
    settle(|| preview(&ui).web().is_mapped() && !preview(&ui).web().is_loading());
    let ended = Rc::new(Cell::new(0));
    watch_end(&page(&tab), &ended);
    watch_end(&preview(&ui), &ended);

    ui.gtk_window().close();
    assert_eq!(ended.get(), 2, "the page and the preview");
    assert!(tab.rendered.borrow().is_none());
    assert!(ui.previews.borrow().is_empty());
    let _ = std::fs::remove_dir_all(&project);
}

/// A question to a process that was still starting was never answered, and
/// it held the page.
#[gtk::test]
fn a_preview_closed_while_it_starts_is_freed() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    for round in 0..6 {
        run(&ui, "markdown.preview");
        if round < 3 {
            settle(|| !preview(&ui).rests().0);
        } else {
            // The editor's scrolling asks too, 40 ms later.
            tab.scroll_line_to_top(40 * round);
            rest(43);
        }
        let web = preview(&ui).web().downgrade();
        run(&ui, "markdown.preview");
        frees(&web);
    }
    done(&ui, &project);
}

/// A page nobody can see gives its process back after a while, and is where
/// the reader left it when it returns.
#[gtk::test]
fn a_hidden_page_rests_and_returns_to_its_line() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    page(&tab).scroll_to_line(41);
    settle(|| page(&tab).top_line() == 41);
    assert_eq!(page(&tab).rests(), (false, false));

    let ended = Rc::new(Cell::new(0));
    watch_end(&page(&tab), &ended);
    open(&ui, &project, "other.md", "# Other\n");
    settle(|| page(&tab).rests() == (false, true));
    ui.focus_view(view_id(&tab));
    settle(|| page(&tab).rests() == (false, false));
    assert_eq!(ended.get(), 0, "a quick look elsewhere costs nothing");

    ui.open_path(&project.join("other.md"));
    settle(|| page(&tab).rests() == (false, true));
    page(&tab).rest();
    settle(|| ended.get() == 1);
    // An edit from elsewhere doesn't wake it.
    let loads = Rc::new(Cell::new(0));
    let count = loads.clone();
    page(&tab)
        .web()
        .connect_load_changed(move |_, _| count.set(count.get() + 1));
    tab.buffer.insert(&mut tab.buffer.end_iter(), "# Last\n");
    rest(400);
    assert!(page(&tab).rests().0);
    assert_eq!(loads.get(), 0, "nothing was loaded");
    assert_eq!(page(&tab).top_line(), 41);

    ui.focus_view(view_id(&tab));
    wait_for_page(&tab);
    assert_eq!(page(&tab).top_line(), 41);
    assert_eq!(page(&tab).line_to_return_to(), Some(41));
    run(&ui, "markdown.render");
    settle(|| tab.top_line() == 41);
    done(&ui, &project);
}

/// Scroll a preview as the wheel does, without the editor.
#[track_caller]
fn wheel_to(tile: &PreviewTile, line: u32) {
    let script = format!(
        "document.querySelector('[data-line=\"{line}\"]').scrollIntoView({{ block: 'start' }})"
    );
    tile.web()
        .evaluate_javascript(&script, None, None, None::<&gio::Cancellable>, |_| {});
    settle(|| tile.seen_line() == Some(line));
}

/// A preview beside its file has a place of its own once it was scrolled.
#[gtk::test]
fn a_hidden_preview_returns_to_where_the_reader_was() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.preview");
    let shown = preview(&ui);
    settle(|| shown.web().is_mapped() && shown.is_drawn());
    // The new tile moved the editor's text, and the preview follows that.
    rest(300);
    // The editor stays at the top.
    wheel_to(&shown, 81);
    ui.new_tab();
    settle(|| !shown.web().is_mapped());
    shown.rest();
    assert!(!shown.is_drawn());
    ui.focus_view(view_id(&tab));
    settle(|| shown.is_drawn());
    let place = Rc::new(Cell::new(None));
    let found = place.clone();
    rest(200);
    shown.web().evaluate_javascript(
        "document.querySelector('[data-line=\"81\"]').getBoundingClientRect().top",
        None,
        None,
        None::<&gio::Cancellable>,
        move |top| found.set(top.ok().map(|top| top.to_double().round())),
    );
    settle(|| place.get().is_some());
    assert_eq!(place.get(), Some(0.0), "line 81 is at the top again");
    assert_eq!(tab.top_line(), 1);
    done(&ui, &project);
}

/// A page the reader never scrolled still leaves the editor where it was.
#[gtk::test]
fn a_rested_page_that_never_moved_leaves_the_editor_alone() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    open(&ui, &project, "other.md", "# Other\n");
    page(&tab).rest();
    assert_eq!(page(&tab).line_to_return_to(), None);
    ui.focus_view(view_id(&tab));
    wait_for_page(&tab);
    assert_eq!(page(&tab).line_to_return_to(), None);
    done(&ui, &project);
}

/// A page whose process started before the view had a size drew one frame
/// and no more: it showed, but its scrolling was never noticed.
#[gtk::test]
fn every_page_goes_on_drawing() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    let draws = |tile: &PreviewTile, what: &str| {
        settle(|| tile.is_drawn());
        let frames = Rc::new(Cell::new(0));
        let count = frames.clone();
        let ask = move |web: &webkit6::WebView, script: &str| {
            let count = count.clone();
            web.evaluate_javascript(
                script,
                Some("gimbal"),
                None,
                None::<&gio::Cancellable>,
                move |value| count.set(value.map_or(0, |value| value.to_int32())),
            );
        };
        ask(
            &tile.web(),
            "window.frames_ = 0; (function next() { window.frames_ += 1; requestAnimationFrame(next); })(); 0",
        );
        rest(400);
        ask(&tile.web(), "window.frames_");
        settle(|| frames.get() > 0);
        assert!(frames.get() > 5, "{what}: {} frames", frames.get());
    };
    run(&ui, "markdown.render");
    draws(&page(&tab), "the page");
    run(&ui, "markdown.preview");
    draws(&preview(&ui), "the preview");
    // And after a rest.
    ui.new_tab();
    settle(|| page(&tab).rests() == (false, true) && preview(&ui).rests() == (false, true));
    page(&tab).rest();
    preview(&ui).rest();
    ui.focus_view(view_id(&tab));
    settle(|| !page(&tab).rests().0 && !preview(&ui).rests().0);
    draws(&page(&tab), "the page again");
    draws(&preview(&ui), "the preview again");
    let web: gtk::Widget = page(&tab).web().upcast();
    let focus = GtkWindowExt::focus(ui.gtk_window());
    assert_eq!(
        focus.as_ref(),
        Some(&web),
        "the keyboard is back on the page"
    );
    done(&ui, &project);
}

fn has_keyboard(ui: &EditorWindow, tile: &PreviewTile) -> bool {
    let web: gtk::Widget = tile.web().upcast();
    GtkWindowExt::focus(ui.gtk_window()).as_ref() == Some(&web)
}

/// The window as it is now, in a new one that isn't on screen yet.
fn started_again(ui: &Rc<EditorWindow>) -> Rc<EditorWindow> {
    let application = ui
        .gtk_window()
        .application()
        .and_then(|application| application.downcast::<adw::Application>().ok())
        .expect("the test application");
    let restored = EditorWindow::new_empty(&ui.state, &application);
    restored.restore_session(&ui.session_state(), 0);
    restored.gtk_window().present();
    settle(|| restored.tabs.borrow().iter().all(|tab| tab.loaded.get()));
    restored
}

#[gtk::test]
fn a_page_that_comes_back_at_start_has_the_keyboard() {
    let (ui, project) = window();
    let tab = open(&ui, &project, "notes.md", &long_markdown());
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    let restored = started_again(&ui);
    let tab = restored.current_tab().expect("the file");
    settle(|| tab.rendered.borrow().is_some());
    wait_for_page(&tab);
    settle(|| has_keyboard(&restored, &page(&tab)));
    restored.gtk_window().destroy();
    done(&ui, &project);
}

/// A resting page that was asked to take the keyboard took it later, from
/// the tile the reader had gone to.
#[gtk::test]
fn a_resting_page_leaves_the_keyboard_alone() {
    let (ui, project, tab, id) = lone_preview();
    run(&ui, "markdown.render");
    wait_for_page(&tab);
    let one = ui.tabs.borrow()[0].clone();
    show_lone_preview(&ui, id);
    page(&tab).rest();
    show_lone_preview(&ui, id);
    // As after Quick Open: the entry that had the keyboard is gone.
    GtkWindowExt::set_focus(ui.gtk_window(), None::<&gtk::Widget>);
    ui.focus_editor();
    settle(|| has_keyboard(&ui, &preview(&ui)));
    ui.pill_clicked(0, false, false);
    assert_eq!(ui.focused_tab_id(), Some(view_id(&one)));
    settle(|| page(&tab).is_drawn());
    rest(100);
    assert_eq!(ui.focused_tab_id(), Some(view_id(&one)));
    assert!(!has_keyboard(&ui, &page(&tab)));
    drop((one, tab));
    done(&ui, &project);
}

/// The editor went on while its preview was out of sight.
#[gtk::test]
fn a_rested_preview_follows_where_the_editor_went() {
    let (ui, project, tab, id) = lone_preview();
    show_lone_preview(&ui, id);
    settle(|| preview(&ui).is_drawn());
    rest(200);
    wheel_to(&preview(&ui), 41);
    ui.focus_view(view_id(&tab));
    settle(|| tab.view.is_mapped());
    rest(100);
    preview(&ui).rest();
    tab.scroll_line_to_top(161);
    settle(|| tab.top_line() == 161);
    show_lone_preview(&ui, id);
    settle(|| preview(&ui).seen_line() == Some(161));
    drop(tab);
    done(&ui, &project);
}

/// Its line was used up on the page that was drawn before the text came.
#[gtk::test]
fn a_lone_preview_comes_back_at_its_line() {
    let (ui, project, tab, id) = lone_preview();
    // The saved line is the one the cursor is in.
    let cursor = tab.buffer.iter_at_line(160).expect("a long file");
    tab.buffer.place_cursor(&cursor);
    show_lone_preview(&ui, id);
    let line = ui
        .session_state()
        .groups
        .iter()
        .flat_map(|group| group.tabs.clone())
        .find(|tab| tab.kind == gt_core::session::TabKind::Preview)
        .map(|tab| tab.cursor_line as u32 + 1)
        .expect("the preview's line");
    assert_eq!(line, 161);
    let restored = started_again(&ui);
    let shown = preview(&restored);
    settle(|| shown.seen_line().is_some());
    rest(500);
    let seen = shown.seen_line().expect("a line");
    assert!(seen.abs_diff(line) <= 4, "{seen}, not {line}");
    restored.gtk_window().destroy();
    drop(tab);
    done(&ui, &project);
}

/// Each pause while typing in a code block kept another copy of it.
#[gtk::test]
fn a_page_keeps_the_colours_of_its_own_blocks_only() {
    let (ui, project) = window();
    let block = |line: &str| format!("```rust\n{line}\n```\n\n```rust\nfn same() {{}}\n```\n");
    let tab = open(&ui, &project, "notes.md", &block("fn a() {}"));
    run(&ui, "markdown.preview");
    let shown = preview(&ui);
    settle(|| shown.cached_blocks() == 2);
    for name in ["ab", "abc", "abcd"] {
        tab.buffer.set_text(&block(&format!("fn {name}() {{}}")));
        shown.restyle();
        rest(50);
        assert_eq!(shown.cached_blocks(), 2, "after {name}");
    }
    done(&ui, &project);
}

// ----- language servers ---------------------------------------------------

/// A window with `main.rs` open on the fake server.
fn served(arguments: &[&str]) -> Option<(Rc<EditorWindow>, PathBuf, Rc<Tab>)> {
    let fake = fake_server_path()?;
    let (ui, project) = window();
    let mut command = vec![fake.to_string_lossy().into_owned()];
    command.extend(arguments.iter().map(|argument| argument.to_string()));
    ui.state.set_lsp_command_for_test("rust", command);
    open(&ui, &project, "one.txt", "one\n");
    let tab = open(&ui, &project, "main.rs", "fn main() {}\n");
    settle(|| tab.doc.lsp.borrow().open);
    Some((ui, project, tab))
}

/// Ask for completions as the suggestion list does, and count the wait's end.
/// The list itself needs the keyboard, and the test display has none.
fn ask(ui: &EditorWindow, tab: &Tab, ended: &Rc<Cell<u32>>) {
    let provider = tab.completion_provider.borrow().clone();
    let provider = provider.expect("the server's provider");
    let position = serde_json::json!({ "line": 0, "character": 2 });
    let (id, answer) = provider.ask_server(position, "fn").expect("a question");
    assert_eq!(ui.completion_waiters.borrow().len(), 1);
    let ended = ended.clone();
    glib::MainContext::default().spawn_local(async move {
        let list = provider.list("fn", id, answer).await;
        assert_eq!(list.n_items(), 0, "nobody answers");
        ended.set(ended.get() + 1);
    });
    // Until the main loop runs, the wait hasn't begun.
    rest(20);
}

#[gtk::test]
fn an_unanswered_completion_ends_with_its_tab_server_and_window() {
    let Some((ui, project, tab)) = served(&["--mute-completions"]) else {
        return;
    };
    // Another file keeps the server busy when the first one closes.
    let other = open(&ui, &project, "lib.rs", "fn lib() {}\n");
    settle(|| other.doc.lsp.borrow().open);
    ui.focus_view(view_id(&tab));
    let client = tab.doc.lsp.borrow().client.expect("a server");
    let ended = Rc::new(Cell::new(0));
    ask(&ui, &tab, &ended);
    drop((tab, other));
    run(&ui, "tab.close");
    settle(|| ended.get() == 1);
    let state = ui.state.lsp.borrow().state(client);
    assert_eq!(state, ClientState::Ready, "the server goes on");

    let tab = open(&ui, &project, "main.rs", "fn main() {}\n");
    settle(|| tab.doc.lsp.borrow().open);
    ask(&ui, &tab, &ended);
    run(&ui, "lsp.restart");
    settle(|| ended.get() == 2);

    // A window that goes while the server works on for another one.
    settle(|| tab.doc.lsp.borrow().open);
    let state = ui.state.clone();
    let application = ui
        .gtk_window()
        .application()
        .and_then(|application| application.downcast::<adw::Application>().ok())
        .expect("the test application");
    let second = EditorWindow::new(&state, &application);
    state.register_window(&second);
    second.present();
    second.open_project(&project);
    let shared = open(&second, &project, "lib.rs", "fn lib() {}\n");
    settle(|| shared.doc.lsp.borrow().open);
    let client = tab.doc.lsp.borrow().client;
    assert_eq!(shared.doc.lsp.borrow().client, client);
    ask(&ui, &tab, &ended);
    drop(tab);
    close_and_free(ui, &project);
    settle(|| ended.get() == 3);
    let client = client.expect("a server");
    assert_eq!(state.lsp.borrow().state(client), ClientState::Ready);
    done(&second, &project);
}

/// The new process has none of the files, also not those in other tabs.
#[gtk::test]
fn a_restarted_server_gets_every_document() {
    let Some((ui, project, tab)) = served(&[]) else {
        return;
    };
    let other = open(&ui, &project, "lib.rs", "fn lib() {}\n");
    settle(|| other.doc.lsp.borrow().open);
    let old = tab.doc.lsp.borrow().client.expect("a server");
    ui.focus_view(view_id(&tab));
    run(&ui, "lsp.restart");
    let new = || {
        ui.state
            .lsp
            .borrow()
            .id_for(&key_of(&tab))
            .expect("a server")
    };
    assert_ne!(new(), old);
    settle(|| ui.state.lsp.borrow().open_count(new()) == 2);
    settle(|| ui.state.lsp.borrow().state(old) == ClientState::Stopped);
    assert!(tab.doc.lsp.borrow().open && other.doc.lsp.borrow().open);
    assert_eq!(other.doc.lsp.borrow().client, Some(new()));
    // Nothing is kept of the old one but how it ended.
    assert_eq!(ui.state.lsp.borrow().name(old), None);
    done(&ui, &project);
}

fn key_of(tab: &Tab) -> ServerKey {
    tab.doc.lsp.borrow().key.clone().expect("a server's key")
}

/// Closing one file stopped the server that another one was waiting for.
#[gtk::test]
fn a_starting_server_stays_for_the_file_that_waits() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = window();
    let command = vec![fake.to_string_lossy().into_owned()];
    ui.state.set_lsp_command_for_test("rust", command);
    let paths = ["main.rs", "lib.rs"].map(|name| project.join(name));
    for path in &paths {
        std::fs::write(path, "fn a() {}\n").expect("a file");
        ui.open_path(path);
    }
    let docs = || ui.unique_documents();
    let clients = || -> Vec<_> {
        docs()
            .iter()
            .filter_map(|doc| doc.lsp.borrow().client)
            .collect()
    };
    settle(|| clients().len() == 2);
    let client = clients()[0];
    if docs().iter().any(|doc| doc.lsp.borrow().open) {
        // It was quicker than us, so there is nothing to see.
        done(&ui, &project);
        return;
    }
    run(&ui, "tab.close");
    settle(|| docs().len() == 1 && docs()[0].lsp.borrow().open);
    assert_eq!(clients(), [client]);
    done(&ui, &project);
}

#[gtk::test]
fn a_server_stops_when_its_last_document_becomes_something_else() {
    let Some((ui, project, tab)) = served(&[]) else {
        return;
    };
    let client = tab.doc.lsp.borrow().client.expect("a server");
    let state = |ui: &EditorWindow| ui.state.lsp.borrow().state(client);
    let open_on = |ui: &EditorWindow| ui.state.lsp.borrow().open_count(client);
    assert_eq!(open_on(&ui), 1);

    // Another name for the same server: it stays, and knows the new name.
    save_as(&ui, &tab, &project.join("lib.rs"));
    settle(|| tab.doc.lsp.borrow().open);
    assert_eq!(tab.doc.lsp.borrow().client, Some(client));
    let uri = tab.doc.lsp.borrow().uri.clone().expect("a name");
    assert!(uri.ends_with("/lib.rs"), "{uri}");
    assert_eq!((open_on(&ui), state(&ui)), (1, ClientState::Ready));

    // Not its business any more.
    save_as(&ui, &tab, &project.join("notes.txt"));
    settle(|| state(&ui) == ClientState::Stopped);
    assert_eq!(open_on(&ui), 0);
    assert_eq!(tab.doc.lsp.borrow().uri, None);
    done(&ui, &project);
}
