// SPDX-License-Identifier: GPL-3.0-or-later
//! Gimbal Text: the GTK4 + libadwaita front end.

mod app;
mod completion;
mod cursors;
mod diagnostics;
mod doc_markup;
mod find;
mod header;
mod hover;
mod log;
mod look;
mod outline_page;
mod platform;
mod popover;
mod preview;
mod quick_open;
mod root;
mod session_picker;
mod settings;
mod shortcuts;
mod sidebar;
mod sidebar_layout;
mod signature;
mod spell;
mod split;
mod title_bar;
mod window;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use gt_core::cli::{self, OpenRequest};

thread_local! {
    /// The process state, alive for as long as the app runs.
    static STATE: RefCell<Option<Rc<app::State>>> = const { RefCell::new(None) };
}

fn main() -> glib::ExitCode {
    // Before anything else: under sudo, GTK would only say "Failed to open
    // display", and the log would land in root's home.
    if cli::running_as_root() {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        eprint!("{}", cli::root_refusal(&args));
        return glib::ExitCode::FAILURE;
    }
    log::start();
    log::install_panic_hook();
    log::install_glib_writer();

    let application = adw::Application::builder()
        .application_id(gt_core::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    application.connect_startup(|_| log::init_primary());
    application.connect_activate(activate);
    application.connect_open(open);
    application.connect_command_line(command_line);
    application.connect_shutdown(|_| log::shutdown());
    application.run()
}

fn state_for(application: &adw::Application) -> Rc<app::State> {
    STATE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(state) = slot.as_ref() {
            return state.clone();
        }
        let state = app::State::new(application);
        *slot = Some(state.clone());
        state
    })
}

/// No arguments (or an application-level activation): raise the last focused
/// window, or open the first one.
fn activate(application: &adw::Application) {
    state_for(application).show_window();
}

/// GIO's `open` signal: files handed over by the shell or another program.
fn open(application: &adw::Application, files: &[gio::File], _hint: &str) {
    let state = state_for(application);
    let targets: Vec<OpenRequest> = files
        .iter()
        .filter_map(|file| file.path())
        .map(|path| OpenRequest {
            path,
            line: None,
            column: None,
        })
        .collect();
    let (folder, targets) = split_open_targets(targets, |path| path.is_dir());
    if folder.is_none() && targets.is_empty() {
        state.show_window();
    } else {
        state.open_with_project(&targets, folder, false);
    }
}

/// A folder sent by `Open` becomes the window's project, as it does on the
/// command line; the remaining files become tabs, and later folders are
/// ignored like later command-line folders.
fn split_open_targets(
    targets: Vec<OpenRequest>,
    is_dir: impl Fn(&Path) -> bool,
) -> (Option<PathBuf>, Vec<OpenRequest>) {
    let mut folder = None;
    let mut files = Vec::new();
    for target in targets {
        if is_dir(&target.path) {
            if folder.is_none() {
                folder = Some(target.path);
            }
        } else {
            files.push(target);
        }
    }
    (folder, files)
}

/// A launch, local or forwarded by GApplication to the running instance.
fn command_line(
    application: &adw::Application,
    command_line: &gio::ApplicationCommandLine,
) -> glib::ExitCode {
    // GApplication passes the caller's whole argv, program name included.
    // A desktop file's `%U` gives file:// URIs; with HANDLES_COMMAND_LINE GIO
    // no longer turns them into paths for us.
    let arguments: Vec<OsString> = command_line
        .arguments()
        .into_iter()
        .skip(1)
        .map(from_uri_argument)
        .collect();
    let cwd = command_line.cwd();
    // A name with `:` is a path when the whole argument exists. Test it
    // against the caller's working directory, not the running instance's.
    let parsed = match cli::parse_with_dirs(
        &arguments,
        |path| {
            let path = match &cwd {
                Some(cwd) if path.is_relative() => cwd.join(path),
                _ => path.to_path_buf(),
            };
            path.exists()
        },
        |path| {
            let path = match &cwd {
                Some(cwd) if path.is_relative() => cwd.join(path),
                _ => path.to_path_buf(),
            };
            path.is_dir()
        },
    ) {
        Ok(parsed) => parsed,
        Err(error) => {
            command_line.printerr_literal(&format!(
                "{error}\nTry “gimbal-text --help” for the options.\n"
            ));
            return glib::ExitCode::new(2);
        }
    };
    if parsed.help {
        command_line.print_literal(cli::HELP);
        return glib::ExitCode::SUCCESS;
    }
    if parsed.version {
        command_line.print_literal(&format!("{} {}\n", gt_core::APP_NAME, gt_core::VERSION));
        return glib::ExitCode::SUCCESS;
    }

    let state = state_for(application);
    if let Some(name) = &parsed.session {
        if state.session_is_started() {
            state.session_open(name);
        } else {
            state.set_startup_session(name);
        }
    }
    let folder = parsed.folder.map(|path| resolve_path(path, cwd.as_deref()));
    let targets: Vec<OpenRequest> = parsed
        .files
        .into_iter()
        .map(|file| resolve_against(file, cwd.as_deref()))
        .collect();
    if targets.is_empty() && folder.is_none() {
        if parsed.new_window {
            state.ensure_started(false);
            state.new_window();
        } else {
            state.show_window();
        }
    } else {
        let tabs = state.open_with_project(&targets, folder, parsed.new_window);
        if parsed.wait {
            // No nested loop: record the waiter and return. GIO keeps the
            // launcher waiting until the tab closes and `done()` runs.
            state.wait_for_tabs(tabs, command_line);
        }
    }
    glib::ExitCode::SUCCESS
}

/// Turn a `file://` URI from a desktop file's `%U` into a plain path.
/// `admin://` stays for `paths::admin_path`; everything else, including a
/// non-local URI, is left for the parser and the open error to report.
fn from_uri_argument(argument: OsString) -> OsString {
    let Some(text) = argument.to_str() else {
        return argument;
    };
    if text.starts_with("admin://") || !text.starts_with("file://") {
        return argument;
    }
    match gio::File::for_uri(text).path() {
        Some(path) => path.into_os_string(),
        None => argument,
    }
}

/// A relative path means the caller's working directory, not the running
/// instance's. `admin://` URIs stay as they are for the app to decode.
fn resolve_against(file: OpenRequest, cwd: Option<&std::path::Path>) -> OpenRequest {
    let is_admin = file
        .path
        .to_str()
        .is_some_and(|path| gt_core::paths::admin_path(path).is_some());
    if is_admin || !file.path.is_relative() {
        return file;
    }
    let Some(cwd) = cwd else {
        return file;
    };
    OpenRequest {
        path: cwd.join(&file.path),
        ..file
    }
}

/// A project folder argument resolved against the caller's directory.
fn resolve_path(path: std::path::PathBuf, cwd: Option<&std::path::Path>) -> std::path::PathBuf {
    match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::{from_uri_argument, resolve_against, split_open_targets};
    use gt_core::cli::OpenRequest;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn request(path: &str, line: Option<u32>) -> OpenRequest {
        OpenRequest {
            path: PathBuf::from(path),
            line,
            column: None,
        }
    }

    #[test]
    fn a_file_uri_from_the_desktop_file_becomes_a_path() {
        assert_eq!(
            from_uri_argument(OsString::from("file:///tmp/a%20b.txt")),
            OsString::from("/tmp/a b.txt")
        );
        assert_eq!(
            from_uri_argument(OsString::from("file:///tmp/a%3A12")),
            OsString::from("/tmp/a:12")
        );
    }

    #[test]
    fn a_plain_path_and_an_admin_uri_are_left_alone() {
        for argument in ["/tmp/notes.md", "notes.md", "admin:///etc/hosts"] {
            assert_eq!(
                from_uri_argument(OsString::from(argument)),
                OsString::from(argument)
            );
        }
    }

    #[test]
    fn a_relative_path_uses_the_callers_working_directory() {
        let resolved = resolve_against(request("notes.md", Some(3)), Some(Path::new("/work")));
        assert_eq!(resolved.path, Path::new("/work/notes.md"));
        assert_eq!(resolved.line, Some(3));
    }

    #[test]
    fn an_absolute_path_and_an_admin_uri_are_untouched() {
        let absolute = resolve_against(request("/etc/hosts", None), Some(Path::new("/work")));
        assert_eq!(absolute.path, Path::new("/etc/hosts"));

        let admin = resolve_against(
            request("admin:///etc/hosts", None),
            Some(Path::new("/work")),
        );
        assert_eq!(admin.path, Path::new("admin:///etc/hosts"));
    }

    #[test]
    fn without_a_caller_directory_a_relative_path_stays_relative() {
        let resolved = resolve_against(request("notes.md", None), None);
        assert!(resolved.path.is_relative());
    }

    #[test]
    fn a_relative_folder_uses_the_callers_working_directory() {
        let folder = super::resolve_path(PathBuf::from("work"), Some(Path::new("/home")));
        assert_eq!(folder, Path::new("/home/work"));
        let absolute = super::resolve_path(PathBuf::from("/work"), Some(Path::new("/home")));
        assert_eq!(absolute, Path::new("/work"));
        let nowhere = super::resolve_path(PathBuf::from("work"), None);
        assert!(nowhere.is_relative());
    }

    #[test]
    fn open_makes_the_first_folder_the_project_and_the_rest_tabs() {
        let is_dir = |path: &Path| path == Path::new("/work") || path == Path::new("/other");
        let (folder, files) = split_open_targets(
            vec![
                request("/work/a.txt", None),
                request("/work", None),
                request("/work/b.txt", Some(4)),
                request("/other", None),
            ],
            is_dir,
        );
        assert_eq!(folder, Some(PathBuf::from("/work")));
        assert_eq!(
            files
                .iter()
                .map(|file| file.path.as_path())
                .collect::<Vec<_>>(),
            [Path::new("/work/a.txt"), Path::new("/work/b.txt")]
        );
        assert_eq!(files[1].line, Some(4));

        let (folder, files) = split_open_targets(vec![request("/work", None)], is_dir);
        assert_eq!(folder, Some(PathBuf::from("/work")));
        assert!(files.is_empty());

        let (folder, files) = split_open_targets(vec![request("/work/a.txt", None)], is_dir);
        assert!(folder.is_none());
        assert_eq!(files.len(), 1);
    }
}
