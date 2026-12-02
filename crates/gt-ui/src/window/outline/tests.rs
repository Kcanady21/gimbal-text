// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::window::tests::{fake_server_path, labels_under, settle};
use gt_core::cli::OpenRequest;

const MARKDOWN: &str =
    "# Notes\n\n## Alpha 😀\nAlpha body\n\n~~~md\n# fenced title\n~~~\n\n## Beta\nBeta body\n";
const NIX: &str = r#"{ config, pkgs, ... }:
let
  port = 22;
in {
  imports = [ ./hardware-configuration.nix ];
  services.openssh.enable = true;
  services = { openssh.ports = [ port ]; };
  networking.hostName = "gimbal-desktop";
  programs.firefox.enable = true;
  environment.systemPackages = with pkgs; [ vim ];
  config = { boot.loader.limine.enable = true; };
}
"#;

fn fixture() -> (Rc<EditorWindow>, PathBuf) {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let app = adw::Application::builder()
        .application_id(format!(
            "io.github.kcanady21.GimbalText.Test.Outline.Run{unique}"
        ))
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE)
        .expect("register scratch application");
    let state = State::new(&app);
    let _ = state.take_recovery();
    let ui = EditorWindow::new(&state, &app);
    state.register_window(&ui);
    let project = std::env::temp_dir().join(format!(
        "gimbal-text-outline-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir(&project).expect("create scratch project");
    ui.open_project(&project);
    ui.present();
    (ui, project)
}

fn open(ui: &Rc<EditorWindow>, path: &Path) -> Rc<Tab> {
    ui.open_path(path);
    settle(|| {
        ui.current_tab()
            .is_some_and(|tab| tab.loaded.get() && tab.path.borrow().as_deref() == Some(path))
    });
    let tab = ui.current_tab().expect("loaded outline document");
    assert_eq!(tab.path.borrow().as_deref(), Some(path));
    tab
}

fn dispatch(ui: &Rc<EditorWindow>, name: &str) {
    ui.state.dispatch(Caller::Ui, Invocation::new(name));
}

fn disable(ui: &EditorWindow, language: &str, project: &Path) {
    ui.state.set_lsp_command_for_test(
        language,
        vec![
            project
                .join("missing-language-server")
                .to_string_lossy()
                .into_owned(),
        ],
    );
}

fn fake_command(ui: &EditorWindow, fake: &Path, wire: &Path, extra: &[&str]) {
    let mut command = vec![
        fake.to_string_lossy().into_owned(),
        "--log".into(),
        wire.to_string_lossy().into_owned(),
    ];
    command.extend(extra.iter().map(|arg| (*arg).to_string()));
    ui.state.set_lsp_command_for_test("markdown", command);
}

fn wait_source(ui: &EditorWindow, source: &str) -> Vec<Symbol> {
    let page = ui.sidebar_outline();
    settle(|| page.snapshot().0 == source);
    let (shown, symbols) = page.snapshot();
    assert_eq!(shown, source);
    symbols
}

fn wait_cursor(ui: &EditorWindow, tab: &Tab, line: i32, column: i32, name: &str) {
    tab.put_cursor(line, column);
    settle(|| ui.sidebar_outline().selected_name().as_deref() == Some(name));
    assert_eq!(ui.sidebar_outline().selected_name().as_deref(), Some(name));
    eprintln!("cursor at line {} selected {name:?}", line + 1);
}

fn done(ui: &Rc<EditorWindow>, project: &Path) {
    ui.finish_session_switch();
    ui.state.lsp.borrow_mut().stop_all();
    std::fs::remove_dir_all(project).unwrap();
}

fn log_entries(source: &str, symbols: &[Symbol]) -> Vec<String> {
    fn walk(source: &str, symbols: &[Symbol], depth: usize, entries: &mut Vec<String>) {
        for symbol in symbols {
            eprintln!(
                "{source}: {:indent$}{} [{}]",
                "",
                symbol.path,
                symbol.name,
                indent = depth * 2
            );
            entries.push(symbol.path.clone());
            walk(source, &symbol.children, depth + 1, entries);
        }
    }
    let mut entries = Vec::new();
    walk(source, symbols, 0, &mut entries);
    eprintln!("{source}: {} symbol(s)", entries.len());
    entries
}

#[gtk::test]
fn page_filters_follows_jumps_and_replaces_fallback_when_the_server_starts() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = fixture();
    let path = project.join("notes.md");
    let wire = project.join("wire.log");
    disable(&ui, "markdown", &project);
    std::fs::write(&path, MARKDOWN).unwrap();
    let tab = open(&ui, &path);

    dispatch(&ui, "view.outline");
    let fallback = wait_source(&ui, "From the Markdown outline");
    assert_eq!(fallback[0].name, "Notes");
    assert_eq!(fallback[0].children.len(), 2);

    fake_command(&ui, &fake, &wire, &[]);
    ui.lsp_reattach_language("markdown");
    let server = wait_source(&ui, "From gt-lsp-fake");
    assert_eq!(server[0].name, "Server outline");
    assert_eq!(server[0].children[0].detail.as_deref(), Some("fake detail"));

    let page = ui.sidebar_outline();
    settle(|| {
        labels_under(page.root.upcast_ref())
            .iter()
            .any(|text| text == "fake detail")
    });
    assert!(labels_under(page.root.upcast_ref()).contains(&"fake detail".to_owned()));
    page.filter.set_text("beTA");
    settle(|| page.displayed_names() == ["Server outline", "Beta"]);
    assert_eq!(page.displayed_names(), ["Server outline", "Beta"]);
    page.filter.set_text("no such symbol");
    settle(|| page.displayed_names().is_empty());
    assert!(labels_under(page.root.upcast_ref()).contains(&"No matching symbols".to_owned()));
    page.filter.set_text("");
    settle(|| page.displayed_names().len() == 3);
    assert_eq!(
        page.displayed_names(),
        ["Server outline", "Alpha 😀", "Beta"]
    );

    tab.view.grab_focus();
    wait_cursor(&ui, &tab, 3, 2, "Alpha 😀");
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(ui.gtk_window()),
        Some(tab.view.clone().upcast())
    );
    wait_cursor(&ui, &tab, 10, 2, "Beta");
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(ui.gtk_window()),
        Some(tab.view.clone().upcast())
    );

    page.list.emit_by_name::<()>("activate", &[&1u32]);
    let (start, end) = tab
        .buffer
        .selection_bounds()
        .expect("outline selects the symbol name");
    assert_eq!(tab.buffer.text(&start, &end, true), "Alpha 😀");
    dispatch(&ui, "navigate.back");
    assert_eq!(tab.cursor_place(), (10, 2));

    let nix = project.join("configuration.nix");
    disable(&ui, "nix", &project);
    std::fs::write(&nix, NIX).unwrap();
    let other = open(&ui, &nix);
    // Group the two open documents into a split, then focus each tile by id.
    ui.pill_clicked(0, false, false);
    ui.pill_clicked(1, false, true);
    ui.group_split();
    assert!(ui.split_view.borrow().is_some());
    ui.focus_view(TabId::from_raw(other.id));
    assert_eq!(wait_source(&ui, "From the Nix outline")[0].name, "let");
    ui.focus_view(TabId::from_raw(tab.id));
    assert_eq!(
        wait_source(&ui, "From gt-lsp-fake")[0].name,
        "Server outline"
    );
    done(&ui, &project);
}

#[gtk::test]
fn flat_symbols_replace_cancelled_results_after_a_burst_of_edits() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = fixture();
    let path = project.join("notes.md");
    let wire = project.join("flat.log");
    fake_command(
        &ui,
        &fake,
        &wire,
        &["--flat-symbols", "--delay-first-symbols", "850"],
    );
    std::fs::write(&path, MARKDOWN).unwrap();
    let tab = open(&ui, &path);
    settle(|| tab.lsp_open());
    assert!(tab.lsp_open());
    let read_wire = || std::fs::read_to_string(&wire).unwrap_or_default();
    let requested = || {
        read_wire()
            .matches("\"method\":\"textDocument/documentSymbol\"")
            .count()
    };
    assert_eq!(requested(), 0);
    dispatch(&ui, "view.outline");
    settle(|| requested() == 1);
    assert_eq!(requested(), 1);
    let mut end = tab.buffer.end_iter();
    tab.buffer.insert(&mut end, "\n## Added");
    tab.buffer.insert(&mut end, " after edits\n");

    let symbols = wait_source(&ui, "From gt-lsp-fake");
    assert_eq!(symbols[0].children.len(), 3);
    assert_eq!(symbols[0].children[2].name, "Added after edits");
    assert_eq!(requested(), 2);
    assert!(read_wire().contains("\"method\":\"$/cancelRequest\""));
    assert_eq!(
        symbols[0].children[0].selection_range,
        symbols[0].children[0].range
    );
    done(&ui, &project);
}

#[gtk::test]
fn a_nix_file_keeps_the_editor_outline_with_a_symbol_server_running() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = fixture();
    let path = project.join("configuration.nix");
    let wire = project.join("nix-symbols.log");
    let command = vec![
        fake.to_string_lossy().into_owned(),
        "--log".into(),
        wire.to_string_lossy().into_owned(),
    ];
    ui.state.set_lsp_command_for_test("nix", command);
    std::fs::write(&path, NIX).unwrap();
    let tab = open(&ui, &path);
    settle(|| tab.lsp_open());
    assert!(tab.lsp_open());
    dispatch(&ui, "view.outline");
    assert_eq!(wait_source(&ui, "From the Nix outline")[0].name, "let");
    // An edit would ask a symbol server again; the Nix outline must not.
    tab.buffer.insert(&mut tab.buffer.end_iter(), "\n");
    let wire_text = || std::fs::read_to_string(&wire).unwrap_or_default();
    settle(|| wire_text().contains("\"method\":\"textDocument/didChange\""));
    assert!(wire_text().contains("\"method\":\"textDocument/didChange\""));
    assert!(!wire_text().contains("\"method\":\"textDocument/documentSymbol\""));
    assert_eq!(ui.sidebar_outline().snapshot().0, "From the Nix outline");
    done(&ui, &project);
}

#[gtk::test]
fn a_ready_server_without_a_symbol_provider_keeps_the_fallback() {
    let Some(fake) = fake_server_path() else {
        return;
    };
    let (ui, project) = fixture();
    let path = project.join("notes.md");
    let wire = project.join("no-symbols.log");
    fake_command(&ui, &fake, &wire, &["--no-symbols"]);
    std::fs::write(&path, MARKDOWN).unwrap();
    let tab = open(&ui, &path);
    settle(|| tab.lsp_open());
    assert!(tab.lsp_open());
    dispatch(&ui, "view.outline");
    assert_eq!(
        wait_source(&ui, "From the Markdown outline")[0].name,
        "Notes"
    );
    assert!(
        !std::fs::read_to_string(&wire)
            .unwrap()
            .contains("\"method\":\"textDocument/documentSymbol\"")
    );
    // A generated document can inspect LSP completions and jump through
    // its fallback outline while both completion providers leave it intact.
    tab.generated.set(true);
    tab.view.set_editable(false);
    assert!(tab.words_provider.borrow().is_none());
    tab.put_cursor(2, 3);
    if !ui.gtk_window().is_active() {
        // GtkSourceCompletion refuses to show without the toplevel's focus
        // (gtk_source_completion_show checks gtk_widget_has_focus); a
        // headless session without a window manager has no active window.
        crate::log!("lsp", "no active window; completion show skipped");
        done(&ui, &project);
        return;
    }
    dispatch(&ui, "editor.complete");
    let completion_requested = || {
        std::fs::read_to_string(&wire)
            .unwrap()
            .contains(r#""method":"textDocument/completion""#)
    };
    settle(completion_requested);
    assert!(completion_requested());
    let before = tab
        .buffer
        .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true);
    ui.accept_completion(
        &tab,
        &CompletionItem {
            label: "should not be inserted".to_string(),
            ..CompletionItem::default()
        },
        Range::new(Position::new(2, 3), Position::new(2, 8)),
    );
    assert_eq!(
        tab.buffer
            .text(&tab.buffer.start_iter(), &tab.buffer.end_iter(), true),
        before
    );
    assert!(!tab.is_modified());
    done(&ui, &project);
}

#[gtk::test]
fn a_folder_and_files_open_as_the_project_and_tabs() {
    let (ui, project) = fixture();
    let folder = project.join("mixed-open");
    std::fs::create_dir(&folder).unwrap();
    let first = folder.join("one.txt");
    let second = folder.join("two.txt");
    std::fs::write(&first, "one\n").unwrap();
    std::fs::write(&second, "two\n").unwrap();
    let requests: Vec<OpenRequest> = [&first, &second]
        .into_iter()
        .map(|path| OpenRequest {
            path: path.clone(),
            line: None,
            column: None,
        })
        .collect();
    let tabs = ui
        .state
        .open_with_project(&requests, Some(folder.clone()), false);
    assert_eq!(tabs.len(), 2);
    settle(|| {
        ui.project_root().as_deref() == Some(folder.as_path())
            && ui.current_tab().is_some_and(|tab| {
                tab.loaded.get() && tab.path.borrow().as_deref() == Some(second.as_path())
            })
    });
    assert_eq!(ui.project_root(), Some(folder.clone()));
    assert_eq!(
        ui.current_tab().unwrap().path.borrow().as_deref(),
        Some(second.as_path())
    );
    done(&ui, &project);
}

#[gtk::test]
fn nix_rows_show_their_own_part_and_filter_by_the_full_path() {
    let (ui, project) = fixture();
    let path = project.join("configuration.nix");
    disable(&ui, "nix", &project);
    std::fs::write(&path, NIX).unwrap();
    let tab = open(&ui, &path);
    dispatch(&ui, "view.outline");
    let symbols = wait_source(&ui, "From the Nix outline");
    let services = symbols
        .iter()
        .find(|symbol| symbol.path == "services")
        .expect("services path");
    assert_eq!(services.name, "services");
    let openssh = services
        .children
        .iter()
        .find(|symbol| symbol.path == "services.openssh")
        .expect("services.openssh path");
    assert_eq!(openssh.name, "openssh");
    assert_eq!(openssh.detail.as_deref(), Some("2 assignments"));

    let page = ui.sidebar_outline();
    for query in ["services.openssh", "openssh", "ssh"] {
        page.filter.set_text(query);
        settle(|| page.displayed_paths() == ["services", "services.openssh"]);
        assert_eq!(
            page.displayed_paths(),
            ["services", "services.openssh"],
            "{query}"
        );
        eprintln!("outline filter {query:?}: {:?}", page.displayed_paths());
    }
    page.filter.set_text("");

    tab.view.grab_focus();
    tab.put_cursor(5, 11);
    settle(|| page.selected_path().as_deref() == Some("services.openssh"));
    assert_eq!(page.selected_path().as_deref(), Some("services.openssh"));
    eprintln!("outline follow selected services.openssh");
    done(&ui, &project);
}

#[gtk::test]
#[ignore = "Broadway live run for M3d-r1"]
fn r1_outline_rows_filters_and_wrapped_sets_on_broadway() {
    let (ui, project) = fixture();
    let flake = project.join("flake.nix");
    let module = project.join("configuration.nix");
    let encryption = project.join("encryption.nix");
    std::fs::write(
        &flake,
        include_str!("../../../../gt-core/tests/fixtures/outline/flake.nix"),
    )
    .unwrap();
    std::fs::write(&module, NIX).unwrap();
    std::fs::write(
        &encryption,
        include_str!("../../../../gt-core/tests/fixtures/outline/encryption.nix"),
    )
    .unwrap();
    disable(&ui, "nix", &project);
    dispatch(&ui, "view.outline");

    for (label, path) in [
        ("configuration.nix", &module),
        ("flake.nix", &flake),
        ("encryption.nix", &encryption),
    ] {
        open(&ui, path);
        let symbols = wait_source(&ui, "From the Nix outline");
        log_entries(label, &symbols);
    }

    open(&ui, &module);
    let symbols = wait_source(&ui, "From the Nix outline");
    let services = symbols
        .iter()
        .find(|symbol| symbol.path == "services")
        .expect("services path");
    assert_eq!(
        services
            .children
            .iter()
            .map(|symbol| symbol.name.as_str())
            .collect::<Vec<_>>(),
        ["openssh"]
    );
    let page = ui.sidebar_outline();
    for query in ["ssh", "services.openssh"] {
        page.filter.set_text(query);
        settle(|| page.displayed_paths() == ["services", "services.openssh"]);
        eprintln!("filter {query:?}: {:?}", page.displayed_paths());
        assert_eq!(
            page.displayed_paths(),
            ["services", "services.openssh"],
            "{query}"
        );
    }
    page.filter.set_text("");

    open(&ui, &encryption);
    let symbols = wait_source(&ui, "From the Nix outline");
    let config = symbols
        .iter()
        .find(|symbol| symbol.path == "config")
        .expect("config block");
    let children = config
        .children
        .iter()
        .map(|symbol| (symbol.name.clone(), symbol.path.clone()))
        .collect::<Vec<_>>();
    eprintln!("encryption.nix config children: {children:?}");
    assert!(!children.is_empty());
    done(&ui, &project);
}

#[gtk::test]
#[ignore = "Broadway live run for M3d-r2"]
fn r2_plain_wrappers_rows_and_widths_on_broadway() {
    let (ui, project) = fixture();
    let flake = project.join("flake.nix");
    let laptop = project.join("laptop.nix");
    let configuration = project.join("configuration.nix");
    std::fs::write(
        &flake,
        include_str!("../../../../gt-core/tests/fixtures/outline/flake.nix"),
    )
    .unwrap();
    std::fs::write(
        &laptop,
        include_str!("../../../../gt-core/tests/fixtures/outline/laptop.nix"),
    )
    .unwrap();
    std::fs::write(
        &configuration,
        include_str!("../../../../gt-core/tests/fixtures/outline/configuration.nix"),
    )
    .unwrap();
    disable(&ui, "nix", &project);
    dispatch(&ui, "view.outline");

    let mut counts = Vec::new();
    for (label, path) in [
        ("flake.nix", &flake),
        ("laptop.nix", &laptop),
        ("configuration.nix", &configuration),
    ] {
        open(&ui, path);
        let symbols = wait_source(&ui, "From the Nix outline");
        log_entries(label, &symbols);
        let count = gt_core::outline::count(&symbols);
        counts.push((label, count));
    }
    assert!(counts.contains(&("laptop.nix", 34)));
    let page = ui.sidebar_outline();

    open(&ui, &flake);
    wait_source(&ui, "From the Nix outline");
    settle(|| {
        page.displayed_names()
            .contains(&"nixpkgs-unstable".to_owned())
    });
    eprintln!("outline page width: {}", page.root.width());

    fn walk(widget: &gtk::Widget, rows: &mut Vec<(String, i32, i32, i32, i32)>) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>()
            && label.has_css_class("gl-outline-name")
        {
            let (_, natural, _, _) = label.measure(gtk::Orientation::Horizontal, -1);
            let detail =
                label
                    .next_sibling()
                    .and_downcast::<gtk::Label>()
                    .map_or((0, 0), |detail| {
                        let (_, natural, _, _) = detail.measure(gtk::Orientation::Horizontal, -1);
                        (detail.width(), natural)
                    });
            rows.push((
                label.text().to_string(),
                label.width(),
                natural,
                detail.0,
                detail.1,
            ));
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            walk(&current, rows);
            child = current.next_sibling();
        }
    }
    let mut rows = Vec::new();
    walk(page.root.upcast_ref(), &mut rows);
    for (name, allocated, natural, detail_allocated, detail_natural) in &rows {
        if [
            "nixpkgs",
            "nixpkgs-unstable",
            "home-manager",
            "mango",
            "gimbal-session",
            "gimbal-files",
            "nixos-hardware",
        ]
        .contains(&name.as_str())
        {
            eprintln!(
                "row {name:?}: name {allocated}/{natural} px, detail {detail_allocated}/{detail_natural} px"
            );
            assert!(allocated >= natural, "{name} is truncated");
        }
    }
    done(&ui, &project);
}

#[gtk::test]
#[ignore = "Broadway live run with installed rust-analyzer and Marksman"]
fn real_servers_and_fallback_on_broadway() {
    let (ui, project) = fixture();
    let markdown = project.join("outline.md");
    let module = project.join("configuration.nix");
    let flake = project.join("flake.nix");
    let cargo = project.join("src/lib.rs");
    std::fs::create_dir(project.join("src")).unwrap();
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"outline_live\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(project.join(".marksman.toml"), "").unwrap();
    std::fs::write(&markdown, MARKDOWN).unwrap();
    std::fs::write(&module, NIX).unwrap();
    std::fs::write(
        &flake,
        include_str!("../../../../gt-core/tests/fixtures/outline/flake.nix"),
    )
    .unwrap();
    std::fs::write(
        &cargo,
        "pub fn alpha() -> i32 {\n    1\n}\n\npub fn beta() -> i32 {\n    2\n}\n",
    )
    .unwrap();
    disable(&ui, "nix", &project);
    disable(&ui, "markdown", &project);
    dispatch(&ui, "view.outline");

    open(&ui, &module);
    let symbols = wait_source(&ui, "From the Nix outline");
    assert!(
        log_entries("configuration.nix fallback", &symbols)
            .contains(&"services.openssh".to_owned())
    );
    open(&ui, &flake);
    let symbols = wait_source(&ui, "From the Nix outline");
    assert!(
        log_entries("Gimbal flake.nix fallback", &symbols)
            .contains(&"nixosConfigurations.gimbal-vm".to_owned())
    );

    open(&ui, &markdown);
    let fallback = wait_source(&ui, "From the Markdown outline");
    let local = log_entries("Markdown fallback", &fallback);
    assert_eq!(local, ["Notes", "Alpha 😀", "Beta"]);

    let rust = open(&ui, &cargo);
    let symbols = wait_source(&ui, "From rust-analyzer");
    let entries = log_entries("rust-analyzer", &symbols);
    assert!(entries.iter().any(|name| name == "alpha"));
    assert!(entries.iter().any(|name| name == "beta"));
    wait_cursor(&ui, &rust, 1, 4, "alpha");
    wait_cursor(&ui, &rust, 5, 4, "beta");

    open(&ui, &markdown);
    ui.state
        .set_lsp_command_for_test("markdown", vec!["marksman".into(), "server".into()]);
    ui.lsp_reattach_language("markdown");
    let symbols = wait_source(&ui, "From marksman");
    let remote = log_entries("Marksman", &symbols);
    eprintln!("Markdown names match: {}", local == remote);
    assert_eq!(local, remote);
    done(&ui, &project);
}
