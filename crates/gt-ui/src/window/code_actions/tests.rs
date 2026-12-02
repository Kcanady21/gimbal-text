// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::window::tests::{fake_server_path, labels_under, settle, test_window_with_project};

const MAIN: &str = "fn main() {\n  let _ = add(1, 2);\n /* 😀 café */ let _ = add(3, 4);\n}\n// many link missing deny apply_edit apply_resource\n";
const LIB: &str = "pub fn add(a: i32, b: i32) -> i32 { a + b }\n";

fn command(ui: &Rc<EditorWindow>, name: &str) {
    ui.state.dispatch(Caller::Ui, Invocation::new(name));
}

fn open(ui: &Rc<EditorWindow>, path: &Path) -> Rc<Tab> {
    ui.open_path(path);
    settle(|| {
        ui.current_tab()
            .is_some_and(|tab| tab.path.borrow().as_deref() == Some(path) && tab.loaded.get())
    });
    let tab = ui.current_tab().expect("loaded tab");
    assert_eq!(tab.path.borrow().as_deref(), Some(path));
    tab
}

fn tab(ui: &EditorWindow, path: &Path) -> Rc<Tab> {
    let index = ui.existing_view_for(path).expect("open file");
    ui.tabs.borrow()[index].clone()
}

fn open_client(tab: &Tab) {
    settle(|| tab.lsp_open());
    assert!(tab.lsp_open(), "{} has a running server", tab.name.borrow());
}

fn point(tab: &Tab, word: &str) {
    let text = text(&tab.buffer);
    let byte = text.find(word).expect("word occurs in fixture");
    let offset = text[..byte].chars().count() as i32 + 1;
    tab.buffer.place_cursor(&tab.buffer.iter_at_offset(offset));
}

fn selected(tab: &Tab) -> String {
    tab.buffer
        .selection_bounds()
        .map(|(start, end)| tab.buffer.text(&start, &end, true).to_string())
        .unwrap_or_default()
}

fn await_reply(ui: &EditorWindow) {
    settle(|| ui.code.pending.borrow().is_empty());
    assert!(ui.code.pending.borrow().is_empty());
}

fn do_rename(ui: &Rc<EditorWindow>, current: &Tab, old: &str, name: &str) {
    point(current, old);
    command(ui, "lsp.rename");
    settle(|| ui.code.rename.borrow().is_some());
    let popover = ui.code.popover.borrow().clone().expect("rename popover");
    let entry = popover
        .child()
        .and_downcast::<gtk::Entry>()
        .expect("rename entry");
    assert_eq!(entry.text().as_str(), old);
    assert!(entry.selection_bounds().is_some());
    entry.set_text(name);
    entry.emit_activate();
    await_reply(ui);
}

fn assert_edit(ui: &EditorWindow, paths: [&Path; 2], before: [&str; 2], replacements: [&str; 2]) {
    settle(|| {
        paths
            .iter()
            .all(|path| ui.existing_view_for(path).is_some() && tab(ui, path).is_modified())
    });
    for ((path, before), replacement) in paths.into_iter().zip(before).zip(replacements) {
        let tab = tab(ui, path);
        assert!(tab.is_modified(), "{} modified", path.display());
        assert!(
            text(&tab.buffer).contains(replacement),
            "{} has {replacement}",
            path.display()
        );
        assert_eq!(std::fs::read(path).unwrap(), before.as_bytes());
        crate::log!("m3c-test", "disk unchanged: {}", path.display());
        tab.buffer.undo();
        assert_eq!(text(&tab.buffer), before.trim_end_matches('\n'));
        assert!(
            !tab.buffer.can_undo(),
            "one undo restored {}",
            path.display()
        );
        crate::log!("m3c-test", "one undo restored {}", path.display());
    }
}

fn clean(ui: &Rc<EditorWindow>, project: &Path) {
    ui.finish_session_switch();
    ui.state.lsp.borrow_mut().stop_all();
    let _ = std::fs::remove_dir_all(project);
}

fn assert_current(ui: &EditorWindow, path: &Path, selection: &str) {
    settle(|| {
        ui.current_path().as_deref() == Some(path)
            && ui
                .current_tab()
                .is_some_and(|tab| selected(&tab) == selection)
    });
    assert_eq!(ui.current_path().as_deref(), Some(path));
    assert_eq!(selected(&tab(ui, path)), selection);
}

#[gtk::test]
fn fake_navigation_rename_and_workspace_edit() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = test_window_with_project();
    let main = project.join("main.rs");
    let lib = project.join("lib.rs");
    let wire = project.join("wire.log");
    ui.state.set_lsp_command_for_test(
        "rust",
        vec![
            fake.to_string_lossy().into_owned(),
            "--log".into(),
            wire.to_string_lossy().into_owned(),
        ],
    );
    ui.state.register_window(&ui);
    std::fs::write(&main, MAIN).unwrap();
    std::fs::write(&lib, LIB).unwrap();
    let source = open(&ui, &main);
    ui.present();
    open_client(&source);

    point(&source, "add");
    command(&ui, "lsp.goto-definition");
    assert_current(&ui, &lib, "add");
    command(&ui, "navigate.back");
    assert_current(&ui, &main, "");
    ui.close_tab_now(ui.existing_view_for(&lib).unwrap());
    assert!(ui.existing_view_for(&lib).is_none());
    assert_current(&ui, &main, "");
    command(&ui, "navigate.forward");
    assert_current(&ui, &lib, "add");
    command(&ui, "navigate.back");
    assert_current(&ui, &main, "");

    point(&source, "many");
    command(&ui, "lsp.goto-definition");
    settle(|| ui.code.definitions.borrow().len() == 3);
    assert_eq!(ui.code.definitions.borrow().len(), 3);
    let popover = ui.code.popover.borrow().clone().unwrap();
    let labels = labels_under(popover.upcast_ref());
    assert!(labels.contains(&"lib.rs:1".to_owned()), "{labels:?}");
    ui.state.dispatch(
        Caller::Ui,
        Invocation::new("lsp.choose-definition").arg("index", 2_i64),
    );
    assert_current(&ui, &lib, "add");
    command(&ui, "navigate.back");
    point(&source, "link");
    command(&ui, "lsp.goto-definition");
    assert_current(&ui, &lib, "add");
    command(&ui, "navigate.back");
    assert_current(&ui, &main, "");
    point(&source, "missing");
    command(&ui, "lsp.goto-definition");
    await_reply(&ui);
    assert_current(&ui, &main, "");

    point(&source, "add");
    command(&ui, "lsp.find-references");
    let references = || {
        labels_under(ui.sidebar.widget().upcast_ref()).contains(&"References to add (3)".to_owned())
    };
    settle(references);
    assert!(references());
    command(&ui, "search.next-result");
    assert_current(&ui, &lib, "add");
    command(&ui, "search.next-result");
    assert_current(&ui, &main, "add");
    command(&ui, "navigate.back");
    assert_current(&ui, &lib, "add");
    command(&ui, "navigate.forward");
    assert_current(&ui, &main, "add");
    command(&ui, "search.clear-references");
    assert!(!ui.sidebar.is_references_for_test());

    point(&source, "deny");
    command(&ui, "lsp.rename");
    await_reply(&ui);
    assert!(ui.code.rename.borrow().is_none());
    do_rename(&ui, &source, "add", "stale");
    assert!(!source.is_modified());
    assert!(!tab(&ui, &lib).is_modified());
    do_rename(&ui, &source, "add", "resource");
    assert!(!source.is_modified());
    assert!(!tab(&ui, &lib).is_modified());
    assert!(!project.join("main.rs.created").exists());
    ui.close_tab_now(ui.existing_view_for(&lib).unwrap());
    assert!(ui.existing_view_for(&lib).is_none());
    do_rename(&ui, &source, "add", "sum");
    assert_edit(&ui, [&main, &lib], [MAIN, LIB], ["sum(1, 2)", "pub fn sum"]);

    open(&ui, &main);
    point(&source, "apply_edit");
    command(&ui, "lsp.goto-definition");
    assert_edit(
        &ui,
        [&main, &lib],
        [MAIN, LIB],
        ["server_add(1, 2)", "pub fn server_add"],
    );
    let response = |pattern: &str| std::fs::read_to_string(&wire).unwrap().contains(pattern);
    settle(|| response("\"id\":\"apply_edit\",\"jsonrpc\":\"2.0\",\"result\":{\"applied\":true}"));
    assert!(response("\"result\":{\"applied\":true}"));
    point(&source, "apply_resource");
    command(&ui, "lsp.goto-definition");
    settle(|| response("\"result\":{\"applied\":false,\"failureReason\""));
    assert!(response("\"result\":{\"applied\":false,\"failureReason\""));
    assert!(!source.is_modified());
    assert!(!tab(&ui, &lib).is_modified());
    clean(&ui, &project);
}

#[gtk::test]
fn fake_formatting_uses_the_selection_and_the_save_deadline() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = test_window_with_project();
    let path = project.join("main.rs");
    let slow = project.join("slow.rs");
    let wire = project.join("wire.log");
    let original = "fn main() {\n  let _ = add(1, 2);\n let _ = add(3, 4);\n}\n";
    let slow_text = format!("{original}// slow-format\n");
    ui.state.set_lsp_command_for_test(
        "rust",
        vec![
            fake.to_string_lossy().into_owned(),
            "--log".into(),
            wire.to_string_lossy().into_owned(),
        ],
    );
    ui.state.register_window(&ui);
    std::fs::write(&path, original).unwrap();
    std::fs::write(&slow, &slow_text).unwrap();
    std::fs::write(
        project.join(".editorconfig"),
        "root = true\n[*.rs]\nindent_style = space\nindent_size = 4\ntab_width = 4\n",
    )
    .unwrap();
    let source = open(&ui, &path);
    ui.present();
    open_client(&source);
    let first = source.buffer.iter_at_line_offset(1, 2).unwrap();
    let end = source.buffer.iter_at_line_offset(1, 19).unwrap();
    source.buffer.select_range(&first, &end);
    let selection = selected(&source);
    command(&ui, "editor.format");
    await_reply(&ui);
    assert!(text(&source.buffer).contains("\n    let _ = add(1, 2);\n let"));
    assert_eq!(selected(&source), selection);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    source.buffer.undo();
    assert_eq!(text(&source.buffer), original.trim_end());
    assert!(!source.buffer.can_undo());
    point(&source, "add");
    command(&ui, "editor.format");
    await_reply(&ui);
    assert_eq!(
        source
            .buffer
            .iter_at_offset(source.buffer.cursor_position())
            .char(),
        'd'
    );
    assert!(text(&source.buffer).contains("\n    let _ = add(3, 4);"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    source.buffer.undo();
    assert_eq!(text(&source.buffer), original.trim_end());
    assert!(!source.buffer.can_undo());

    assert!(!ui.state.config().format_on_save);
    command(&ui, "file.save");
    settle(|| !source.is_modified());
    let before = std::fs::read_to_string(&wire).unwrap();
    let count = |wire: &str| {
        wire.matches("\"method\":\"textDocument/formatting\"")
            .count()
    };
    assert_eq!(count(&before), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    command(&ui, "editor.format-on-save");
    command(&ui, "file.save");
    settle(|| {
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("\n    let")
    });
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("\n    let _ = add(3, 4);")
    );
    let wire_text = std::fs::read_to_string(&wire).unwrap();
    assert_eq!(count(&wire_text), 2);
    assert!(wire_text.contains("\"insertSpaces\":true,\"tabSize\":4"));

    let source = open(&ui, &slow);
    open_client(&source);
    let mut iter = source.buffer.end_iter();
    source.buffer.insert(&mut iter, " late");
    let started = Instant::now();
    command(&ui, "file.save");
    settle(|| !source.is_modified());
    assert!(started.elapsed() >= SAVE_FORMAT_TIMEOUT);
    assert!(!source.is_modified());
    let saved = format!("{} late\n", slow_text.trim_end());
    assert_eq!(std::fs::read_to_string(&slow).unwrap(), saved);
    let ready = || {
        std::fs::read_to_string(&wire)
            .unwrap()
            .contains("fake: cancel")
    };
    settle(ready);
    assert!(ready());
    assert_eq!(text(&source.buffer), saved.trim_end());
    crate::log!(
        "m3c-test",
        "slow formatting reply ignored and unformatted bytes saved"
    );
    command(&ui, "editor.format-on-save");
    clean(&ui, &project);
}

#[gtk::test]
#[ignore = "requires the installed Rust 1.95.0 rust-analyzer and rustfmt"]
fn real_rust_analyzer_navigation_rename_and_formatting() {
    let (ui, project) = test_window_with_project();
    let main = project.join("src/main.rs");
    let lib = project.join("src/lib.rs");
    let original = "fn main(){\n let _=m3c_live::add(1,2);\n   let _=m3c_live::add(3,4);\n}\n";
    assert!(gt_core::lsp::servers::program_on_path(
        "rust-analyzer",
        gt_core::lsp::client::default_path_env().as_deref()
    ));
    ui.state
        .set_lsp_command_for_test("rust", vec!["rust-analyzer".into()]);
    ui.state.register_window(&ui);
    std::fs::create_dir(project.join("src")).unwrap();
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"m3c_live\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(&main, original).unwrap();
    std::fs::write(&lib, LIB).unwrap();
    let source = open(&ui, &main);
    ui.present();
    open_client(&source);
    // `Ready` means initialize finished. Cargo metadata and indexing can
    // finish later. Retry the actual command until the workspace is loaded.
    for _ in 0..20 {
        point(&source, "add");
        command(&ui, "lsp.goto-definition");
        await_reply(&ui);
        let until = Instant::now() + Duration::from_millis(250);
        settle(|| ui.current_path().as_deref() == Some(&lib) || Instant::now() >= until);
        if ui.current_path().as_deref() == Some(&lib) {
            break;
        }
    }
    assert_current(&ui, &lib, "add");
    command(&ui, "navigate.back");
    assert_current(&ui, &main, "");
    point(&source, "add");
    command(&ui, "lsp.find-references");
    let references = || {
        labels_under(ui.sidebar.widget().upcast_ref()).contains(&"References to add (3)".to_owned())
    };
    settle(references);
    assert!(references());
    command(&ui, "search.clear-references");
    do_rename(&ui, &source, "add", "sum");
    assert_edit(
        &ui,
        [&main, &lib],
        [original, LIB],
        ["m3c_live::sum(1,2)", "pub fn sum"],
    );

    open(&ui, &main);
    point(&source, "add");
    command(&ui, "editor.format");
    await_reply(&ui);
    let formatted =
        "fn main() {\n    let _ = m3c_live::add(1, 2);\n    let _ = m3c_live::add(3, 4);\n}\n";
    assert_eq!(text(&source.buffer), formatted.trim_end());
    assert_eq!(
        source
            .buffer
            .iter_at_offset(source.buffer.cursor_position())
            .char(),
        'd'
    );
    assert_eq!(std::fs::read_to_string(&main).unwrap(), original);
    source.buffer.undo();
    assert_eq!(text(&source.buffer), original.trim_end());

    assert!(!ui.state.config().format_on_save);
    let saved_signal = Rc::new(Cell::new(false));
    let callback = saved_signal.clone();
    ui.save_tab_then(&source, false, Box::new(move |_, _| callback.set(true)));
    settle(|| saved_signal.get());
    assert!(saved_signal.get());
    assert_eq!(std::fs::read_to_string(&main).unwrap(), original);
    crate::log!(
        "m3c-test",
        "rust-analyzer save with Format on Save off preserved indentation"
    );
    command(&ui, "editor.format-on-save");
    command(&ui, "file.save");
    settle(|| std::fs::read_to_string(&main).unwrap() == formatted);
    assert_eq!(std::fs::read_to_string(&main).unwrap(), formatted);
    crate::log!(
        "m3c-test",
        "rust-analyzer save with Format on Save on wrote rustfmt output"
    );
    command(&ui, "editor.format-on-save");
    clean(&ui, &project);
}

#[gtk::test]
#[ignore = "requires the installed marksman"]
fn real_marksman_renames_heading_and_incoming_link() {
    let (ui, project) = test_window_with_project();
    let heading = project.join("heading.md");
    let link = project.join("link.md");
    let original = "# Project\n\n## Alpha Title\n\nContent.\n";
    let incoming = "# Notes\n\nSee [the heading](heading.md#alpha-title).\n";
    assert!(gt_core::lsp::servers::program_on_path(
        "marksman",
        gt_core::lsp::client::default_path_env().as_deref()
    ));
    ui.state
        .set_lsp_command_for_test("markdown", vec!["marksman".into(), "server".into()]);
    ui.state.register_window(&ui);
    std::fs::write(project.join(".marksman.toml"), "").unwrap();
    std::fs::write(&heading, original).unwrap();
    std::fs::write(&link, incoming).unwrap();
    let source = open(&ui, &heading);
    ui.present();
    open_client(&source);
    do_rename(&ui, &source, "Alpha Title", "Beta Title");
    assert_edit(
        &ui,
        [&heading, &link],
        [original, incoming],
        ["## Beta Title", "heading.md#beta-title"],
    );
    clean(&ui, &project);
}

/// M4e: Format Document collapses the extra cursors; a rename keeps them,
/// and a cursor inside the renamed name ends up after the new name.
#[gtk::test]
fn m4e_formatting_collapses_and_a_rename_keeps_extra_cursors() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = test_window_with_project();
    let main = project.join("main.rs");
    let lib = project.join("lib.rs");
    ui.state
        .set_lsp_command_for_test("rust", vec![fake.to_string_lossy().into_owned()]);
    ui.state.register_window(&ui);
    std::fs::write(&main, MAIN).unwrap();
    std::fs::write(&lib, LIB).unwrap();
    std::fs::write(
        project.join(".editorconfig"),
        "root = true\n[*.rs]\nindent_style = space\nindent_size = 4\ntab_width = 4\n",
    )
    .unwrap();
    let source = open(&ui, &main);
    ui.present();
    open_client(&source);

    // A caret inside the second `add` and one in `main`.
    let body = text(&source.buffer);
    let second_add = body.match_indices("add").nth(1).unwrap().0;
    let inside = body[..second_add].chars().count() + 1;
    let in_main = body[..body.find("main").unwrap()].chars().count() + 2;
    source.view.toggle_cursor_at(inside);
    source.view.toggle_cursor_at(in_main);
    assert_eq!(source.view.extra_count(), 2);
    do_rename(&ui, &source, "add", "plus");
    settle(|| text(&source.buffer).contains("plus(3, 4)"));
    assert_eq!(source.view.extra_count(), 2, "the rename keeps them");
    let after = text(&source.buffer);
    let second_plus = after.match_indices("plus").nth(1).unwrap().0;
    let after_plus = after[..second_plus].chars().count() + 4;
    let heads: Vec<usize> = source
        .view
        .cursor_set()
        .selections()
        .iter()
        .map(|selection| selection.head)
        .collect();
    assert!(
        heads.contains(&after_plus),
        "the cursor inside `add` moved after `plus` ({heads:?}, {after_plus})"
    );

    // The rename may have made lib.rs current; switch back to main.rs's
    // own tab (opening the path again could load the unsaved file afresh).
    let index = ui.existing_view_for(&main).expect("main.rs is open");
    ui.set_active(index);
    settle(|| ui.current_path().as_deref() == Some(main.as_path()));
    let source = tab(&ui, &main);
    point(&source, "plus");
    source.view.toggle_cursor_at(in_main);
    assert_eq!(source.view.extra_count(), 1);
    assert_eq!(ui.current_path().as_deref(), Some(main.as_path()));
    command(&ui, "editor.format");
    await_reply(&ui);
    assert_eq!(source.view.extra_count(), 0, "formatting collapses");
    clean(&ui, &project);
}
