// SPDX-License-Identifier: GPL-3.0-or-later
//! The process state: config, the one look, the open windows and the
//! dispatcher every menu and shortcut goes through.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::look::Look;
use crate::shortcuts::same_accelerator;
use crate::window::EditorWindow;
use gt_core::cli::OpenRequest;
use gt_core::command::{self, ArgValue, Caller, Invocation};
use gt_core::config::{
    self, Config, DEFAULT_OPACITY, DEFAULT_SPLIT_GAP, MAX_EDITOR_ZOOM, MAX_OPACITY, MAX_SCALE,
    MAX_SPLIT_GAP, MAX_UI_TEXT_SIZE, MIN_EDITOR_ZOOM, MIN_OPACITY, MIN_SCALE, MIN_UI_TEXT_SIZE,
    READING_COLORS, SPLIT_GAP_STEP,
};
use gt_core::lsp::{self, LspManager, ServerEvent};
use gt_core::paths;
use gt_core::session::{self, Session, SessionInfo};
use gt_core::workspace::FocusDir;

/// One step of `view.scale-up`/`down`, in the same hundredths the config
/// stores.
pub const SCALE_STEP: f64 = 0.05;
/// One step of `view.text-zoom-*`.
pub const EDITOR_ZOOM_STEP: f64 = 0.10;
/// One step of `view.ui-text-*`.
pub const UI_TEXT_STEP: f64 = 0.05;
/// One step of the window opacity, the same 5 % the slider uses.
pub const OPACITY_STEP: f64 = 0.05;

/// Keys that Vim mode owns. While Vim mode is on these are not application
/// accelerators, so GtkSourceView's Vim context receives them; the ☰ menu
/// still shows them (Kyle, Nov 30). Compared after lowercasing.
pub const VIM_TAKEN_ACCELERATORS: &[&str] = &[
    "<control>w",
    "<control>i",
    "<control>h",
    "<control>g",
    "<control><shift>g",
];

pub struct State {
    application: adw::Application,
    config: RefCell<Config>,
    config_path: Option<PathBuf>,
    pub look: Rc<Look>,
    scale: Cell<f64>,
    windows: RefCell<Vec<Rc<EditorWindow>>>,
    /// The window that was focused last; the second launch opens there.
    last_focused: RefCell<Weak<EditorWindow>>,
    /// `--wait` calls still waiting on tabs. A tab close finishes the matching
    /// call with `ApplicationCommandLine::done()`.
    waiters: RefCell<Vec<Rc<Waiter>>>,
    next_tab_id: Cell<u64>,
    /// Unsaved buffers found at start. The first window takes them.
    recovered: RefCell<Vec<gt_core::recovery::Recovered>>,
    /// GTK said the session is ending. Closing must then stay silent, as M1c
    /// decided: recovery snapshots already keep the edits for the next start.
    session_ending: Cell<bool>,
    /// Where the named sessions live, if `XDG_STATE_HOME`/`HOME` gave a path.
    session_paths: Option<session::Paths>,
    /// The session in use.
    session_name: RefCell<String>,
    /// The one-shot debounce that writes the working session.
    session_timer: RefCell<Option<glib::SourceId>>,
    /// A restore or switch is running: its windows must not save over the
    /// session they are replacing.
    session_restoring: Cell<bool>,
    session_switching: Cell<bool>,
    /// The first activation has already restored (or decided not to).
    session_started: Cell<bool>,
    /// Session-restored files still loading. A save waits until this is zero.
    session_restore_loads: Cell<usize>,
    /// A shortcut row is capturing, so the application accelerators are
    /// cleared: GTK runs them before the dialog's Capture-phase controller
    /// (M2e r2).
    accelerators_suspended: Cell<bool>,
    /// The live Mango config's bindings, if the file exists (M4a). Read once
    /// at start and never written.
    desktop_keys: Vec<gt_core::desktop_keys::KeyBind>,
    /// Every language server in this process. A window asks it for a client
    /// and sends its documents' changes; the manager owns the processes.
    pub lsp: RefCell<LspManager>,
}

/// One `--wait` still in progress: the tabs it follows, the launching
/// command line to finish, and the application hold that keeps the primary
/// alive until then.
struct Waiter {
    tabs: RefCell<Vec<u64>>,
    command_line: gio::ApplicationCommandLine,
    _hold: gio::ApplicationHoldGuard,
}

impl State {
    pub fn new(application: &adw::Application) -> Rc<Self> {
        // Tests must never write a developer's real `config.toml` when they
        // dispatch a `shortcut.*` command. A test that needs a file sets
        // `GIMBAL_TEXT_TEST_CONFIG`, the same shape as the session guard.
        let config_path = if cfg!(test) && std::env::var_os("GIMBAL_TEXT_TEST_CONFIG").is_none() {
            None
        } else {
            config::default_path()
        };
        let loaded = config::load(config_path.as_deref());
        for warning in &loaded.warnings {
            crate::log!("config", "{warning}");
        }
        let config = loaded.config;
        if config_path.is_none() {
            crate::log!("config", "no config path; using defaults");
        }
        let desktop_keys = gt_core::desktop_keys::load_live();
        for warning in &desktop_keys.warnings {
            crate::log!("desktop-keys", "{warning}");
        }
        let look = Look::new(&config);
        let recovered = crate::window::recovery_store_opt()
            .map(|store| store.scan())
            .unwrap_or_default();
        if !recovered.is_empty() {
            crate::log!(
                "recovery",
                "found {} unsaved buffer(s) to restore",
                recovered.len()
            );
        }
        // Unit tests never touch a developer's real session directory.
        let session_paths = if cfg!(test) && std::env::var_os("GIMBAL_TEXT_TEST_SESSIONS").is_none()
        {
            None
        } else {
            session::default_paths()
        };
        let session_name = session_paths
            .as_ref()
            .map(session::read_current)
            .unwrap_or_else(|| session::DEFAULT_NAME.to_string());
        let state = Rc::new(Self {
            application: application.clone(),
            scale: Cell::new(config.scale),
            config: RefCell::new(config),
            config_path,
            look,
            windows: RefCell::new(Vec::new()),
            last_focused: RefCell::new(Weak::new()),
            waiters: RefCell::new(Vec::new()),
            next_tab_id: Cell::new(0),
            recovered: RefCell::new(recovered),
            session_ending: Cell::new(false),
            session_paths,
            session_name: RefCell::new(session_name),
            session_timer: RefCell::new(None),
            session_restoring: Cell::new(false),
            session_switching: Cell::new(false),
            session_started: Cell::new(false),
            session_restore_loads: Cell::new(0),
            accelerators_suspended: Cell::new(false),
            desktop_keys: desktop_keys.keys,
            lsp: RefCell::new(LspManager::new()),
        });
        state.install_actions();
        {
            let events = state.lsp.borrow().receiver();
            let weak = Rc::downgrade(&state);
            glib::spawn_future_local(async move {
                while let Ok(event) = events.recv().await {
                    let Some(state) = weak.upgrade() else {
                        return;
                    };
                    state.handle_lsp_event(event);
                }
            });
        }
        let weak = Rc::downgrade(&state);
        state.look.set_on_scheme_change(move || {
            if let Some(state) = weak.upgrade() {
                state.apply_style_scheme();
            }
        });
        let weak = Rc::downgrade(&state);
        state.application.connect_query_end(move |_| {
            if let Some(state) = weak.upgrade() {
                // Logout: save silently, then let the windows close without a
                // prompt; recovery keeps the edits, as M1e decided.
                state.save_session_now();
                for window in state.window_list() {
                    window.keep_copies();
                }
                state.session_ending.set(true);
                crate::log!(
                    "session",
                    "the session is ending; windows close without asking and recovery keeps the edits"
                );
            }
        });
        let config = state.config.borrow();
        crate::log!(
            "config",
            "scale {:.2}, ui text {:.2}, opacity {:.2}, editor zoom {:.2}, font {:?}, editor font {:?}, scheme {:?}, reading colours {:?}, {} shortcut(s)",
            config.scale,
            config.ui_text_size,
            config.opacity,
            config.editor_zoom,
            config.font,
            config.editor_font,
            config.color_scheme,
            config.reading_colors,
            config.shortcuts.len()
        );
        drop(config);
        state
    }

    pub fn config(&self) -> std::cell::Ref<'_, Config> {
        self.config.borrow()
    }

    /// A test points one language's entry at `gt-lsp-fake` through the same
    /// config override the real table reads, so no test depends on Kyle's
    /// `PATH`.
    #[cfg(test)]
    pub fn set_lsp_command_for_test(&self, language: &str, command: Vec<String>) {
        let mut config = self.config.borrow_mut();
        config.lsp.entry(language.to_string()).or_default().command = Some(command);
    }

    /// The server table's answer for one file: its command, settings and root,
    /// or `None` when the language is off or its program is not on `PATH`.
    pub fn lsp_server_for(
        &self,
        language: &str,
        path: &Path,
        project: Option<&Path>,
    ) -> Option<lsp::servers::ResolvedServer> {
        let path_env = lsp::client::default_path_env();
        let config = self.config.borrow();
        lsp::servers::resolve(language, path, project, &config, path_env.as_deref())
    }

    /// Give a `ServerEvent` to the manager, the log and every window.
    fn handle_lsp_event(self: &Rc<Self>, event: ServerEvent) {
        self.lsp.borrow_mut().note_event(&event);
        if let ServerEvent::ApplyEdit(request) = event {
            let window = self
                .active_window()
                .filter(|ui| ui.uses_client(request.client))
                .or_else(|| {
                    self.window_list()
                        .into_iter()
                        .find(|ui| ui.uses_client(request.client))
                });
            if let Some(window) = window {
                window.apply_server_edit(request);
            } else {
                request.respond(Err("No editor window has a document open for this server"));
            }
            return;
        }
        match &event {
            ServerEvent::ApplyEdit(_) => unreachable!(),
            ServerEvent::Started {
                name,
                command,
                key,
                startup_note,
                ..
            } => {
                crate::log!(
                    "lsp",
                    "{name} starting: {command} (root {})",
                    key.root.display()
                );
                if let Some(note) = startup_note {
                    crate::log!("lsp", "{note}");
                }
            }
            ServerEvent::Ready {
                name,
                sync,
                save_include_text,
                ..
            } => crate::log!(
                "lsp",
                "{name} ready: sync {sync:?}, include text on save: {save_include_text}"
            ),
            ServerEvent::Diagnostics {
                name,
                uri,
                version,
                diagnostics,
                ..
            } => crate::log!(
                "lsp",
                "{name} published {} diagnostic(s) for {uri} (version {:?})",
                diagnostics.len(),
                version
            ),
            ServerEvent::Crashed {
                name,
                restart_in_ms,
                gave_up,
                ..
            } => {
                if *gave_up {
                    crate::log!("lsp", "{name} crashed 3 times in 5 minutes; not restarting");
                } else {
                    crate::log!(
                        "lsp",
                        "{name} crashed; restarting in {} ms",
                        restart_in_ms.unwrap_or(0)
                    );
                }
            }
            ServerEvent::Stopped { name, .. } => crate::log!("lsp", "{name} stopped"),
            ServerEvent::Failed { name, message, .. } => {
                crate::log!("lsp", "{name} failed: {message}")
            }
            ServerEvent::Traffic {
                name,
                outgoing,
                summary,
                ..
            } => crate::log_verbose!(
                "lsp",
                "{} {name}: {summary}",
                if *outgoing { "send" } else { "recv" }
            ),
            ServerEvent::Stderr { name, line, .. } => {
                crate::log_verbose!("lsp", "{name}: {line}")
            }
            ServerEvent::LogMessage { name, message, .. } => {
                crate::log_verbose!("lsp", "{name}: {message}")
            }
            ServerEvent::Response { id, error, .. } => {
                if error.is_some() {
                    crate::log_verbose!("lsp", "response id {id} is an error");
                } else {
                    crate::log_verbose!("lsp", "response id {id}");
                }
            }
        }
        for window in self.window_list() {
            window.handle_lsp_event(&event);
        }
    }

    /// `lsp.set-enabled`: write the switch choice, then stop or reattach that
    /// language's servers. A failed write still applies in memory for this
    /// session and is logged.
    pub fn set_lsp_enabled(self: &Rc<Self>, language: &str, enabled: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.lsp.entry(language.to_string()).or_default().enabled = Some(enabled);
        }
        if let Some(path) = &self.config_path
            && let Err(error) = config::write_lsp_enabled(path, language, enabled)
        {
            crate::log!("lsp", "cannot write {language} enabled: {error}");
        }
        if enabled {
            self.reattach_lsp_language(language);
        } else {
            self.stop_lsp_language(language);
        }
        crate::log!(
            "lsp",
            "{language} is {} (config.toml)",
            if enabled { "on" } else { "off" }
        );
    }

    /// Restart every server of `language`: stop, then let each window
    /// reattach its documents, which resets the crash count.
    pub fn restart_lsp_language(self: &Rc<Self>, language: &str) {
        self.lsp.borrow_mut().stop_language(language);
        self.reattach_lsp_language(language);
        crate::log!("lsp", "restarting every {language} server");
    }

    pub fn stop_lsp_language(self: &Rc<Self>, language: &str) {
        self.lsp.borrow_mut().stop_language(language);
        for window in self.window_list() {
            window.lsp_language_stopped(language);
        }
        crate::log!("lsp", "stopped every {language} server");
    }

    fn reattach_lsp_language(self: &Rc<Self>, language: &str) {
        for window in self.window_list() {
            window.lsp_reattach_language(language);
        }
    }

    /// Take the recovered buffers for the first window; later windows start
    /// with an untitled tab.
    pub fn take_recovery(&self) -> Vec<gt_core::recovery::Recovered> {
        std::mem::take(&mut *self.recovered.borrow_mut())
    }

    // ----- sessions ------------------------------------------------------

    pub fn session_name(&self) -> String {
        self.session_name.borrow().clone()
    }

    pub fn session_is_started(&self) -> bool {
        self.session_started.get()
    }

    /// `--session NAME` before the first activation selects the session to
    /// restore. Once windows exist, the command path switches instead.
    pub fn set_startup_session(&self, name: &str) {
        let name = name.trim();
        if self.session_started.get() || !session::valid_name(name) {
            return;
        }
        self.set_session_name(name);
        crate::log!("session", "starting in session {name}");
    }

    fn set_session_name(&self, name: &str) {
        *self.session_name.borrow_mut() = name.to_string();
        if let Some(paths) = &self.session_paths
            && let Err(error) = session::write_current(paths, name)
        {
            crate::log!("session", "cannot write the current name: {error}");
        }
        for window in self.window_list() {
            window.refresh_title();
        }
    }

    fn session_file(&self, name: &str) -> Option<PathBuf> {
        self.session_paths
            .as_ref()
            .map(|paths| session::session_file(paths, name))
    }

    fn home() -> PathBuf {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Every named session for the picker, newest first.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.session_paths
            .as_ref()
            .map(|paths| session::list(paths, &Self::home()))
            .unwrap_or_default()
    }

    /// The first activation restores the working session. `--new-window`
    /// skips the restore and only adds a window; so does `restore_session =
    /// false`, which still saves sessions but starts with an empty window.
    pub fn ensure_started(self: &Rc<Self>, restore: bool) {
        if self.session_started.replace(true) {
            return;
        }
        let restore = restore && self.config.borrow().restore_session;
        if restore && self.session_paths.is_some() && self.window_list().is_empty() {
            self.restore_current_session();
        }
    }

    fn restore_current_session(self: &Rc<Self>) {
        let Some(paths) = self.session_paths.clone() else {
            self.new_window();
            return;
        };
        let name = self.session_name();
        let path = session::session_file(&paths, &name);
        let loaded = session::load(&path, &Self::home(), |candidate| candidate.exists());
        let mut problem = None;
        if !loaded.problems.is_empty() {
            for message in &loaded.problems {
                crate::log!("session", "{message}");
            }
            problem = Some(loaded.problems[0].to_string());
            match session::preserve_bad(&path) {
                Ok(bad) => crate::log!("session", "kept the bad file at {}", bad.display()),
                Err(error) => crate::log!("session", "cannot keep the bad file: {error}"),
            }
        }
        let _ = session::write_current(&paths, &name);

        self.session_restoring.set(true);
        let mut windows = Vec::new();
        for (index, state) in loaded.session.windows.iter().enumerate() {
            let window = EditorWindow::new_empty(self, &self.application);
            window.restore_session(state, index);
            self.register_window(&window);
            windows.push(window);
        }
        if self.session_restore_loads.get() == 0 {
            self.session_restoring.set(false);
        }
        if windows.is_empty() {
            self.session_restoring.set(false);
            self.new_window();
            return;
        }
        let focused = loaded
            .session
            .focused_window
            .min(windows.len().saturating_sub(1));
        for window in &windows {
            window.present();
        }
        windows[focused].present();
        self.note_focused(&windows[focused]);

        // Crash recovery still runs after a session restore: the session
        // stores no text, so unsaved buffers come back through M1c.
        let recovered = self.take_recovery();
        for buffer in recovered {
            windows[focused].open_recovered(buffer);
        }
        if let Some(problem) = problem {
            crate::log!("session", "starting with one empty window: {problem}");
            windows[focused]
                .toast("The session file couldn't be read; starting with one empty window.");
        }
        if loaded.missing_files > 0 {
            let count = loaded.missing_files;
            windows[focused].toast(&format!(
                "{count} file{} from the session {} not found.",
                if count == 1 { "" } else { "s" },
                if count == 1 { "was" } else { "were" }
            ));
        }
        crate::log!(
            "session",
            "restored {name} ({} windows, {} views)",
            windows.len(),
            loaded.session.view_count()
        );
    }

    /// A restored window has this many files still loading; the session must
    /// not be written until every one arrives.
    pub fn begin_restore_loads(&self, count: usize) {
        self.session_restore_loads
            .set(self.session_restore_loads.get() + count);
    }

    pub fn finish_restore_load(&self) {
        let left = self.session_restore_loads.get().saturating_sub(1);
        self.session_restore_loads.set(left);
        if left == 0 && !self.session_switching.get() {
            self.session_restoring.set(false);
        }
    }

    /// Write the working session now, unless a restore or switch owns it.
    pub fn save_session_now(&self) {
        if self.session_restoring.get() || self.session_switching.get() {
            return;
        }
        let Some(paths) = self.session_paths.clone() else {
            return;
        };
        let name = self.session_name();
        let windows = self.window_list();
        if windows.is_empty() {
            return;
        }
        let focused = windows
            .iter()
            .position(|window| {
                self.last_focused
                    .borrow()
                    .upgrade()
                    .is_some_and(|open| Rc::ptr_eq(&open, window))
            })
            .unwrap_or(0);
        let session = Session {
            focused_window: focused,
            windows: windows
                .iter()
                .map(|window| window.session_state())
                .collect(),
        };
        let path = session::session_file(&paths, &name);
        match session::save(&path, &session) {
            Ok(()) => {
                crate::log!(
                    "session",
                    "saved {name} ({} windows, {} views)",
                    session.windows.len(),
                    session.view_count()
                );
                for (index, window) in session.windows.iter().enumerate() {
                    let counts: Vec<Vec<usize>> = window
                        .groups
                        .iter()
                        .map(|group| group.columns.iter().map(Vec::len).collect())
                        .collect();
                    let widths: Vec<String> = window
                        .groups
                        .iter()
                        .map(|group| format!("{:?}", group.widths))
                        .collect();
                    let cursors: Vec<String> = window
                        .groups
                        .iter()
                        .flat_map(|group| &group.tabs)
                        .map(|tab| {
                            let file = tab
                                .file
                                .as_deref()
                                .and_then(Path::file_name)
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "Untitled".to_string());
                            format!("{file}@{}", tab.cursor_line + 1)
                        })
                        .collect();
                    crate::log!(
                        "session",
                        "window {} saved: columns {:?}, widths {:?}, cursors [{}]",
                        index + 1,
                        counts,
                        widths,
                        cursors.join(", ")
                    );
                }
            }
            Err(error) => crate::log!("session", "cannot write {}: {error}", path.display()),
        }
    }

    /// Ask for one write about a second after the last layout or cursor
    /// change.
    pub fn schedule_session_save(self: &Rc<Self>) {
        if self.session_paths.is_none()
            || self.session_restoring.get()
            || self.session_switching.get()
        {
            return;
        }
        if let Some(source) = self.session_timer.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(Duration::from_secs(1), move || {
            if let Some(state) = weak.upgrade() {
                // The one-shot has fired: forget its id before saving, so a
                // later schedule never removes a source that no longer exists.
                *state.session_timer.borrow_mut() = None;
                state.save_session_now();
            }
        });
        *self.session_timer.borrow_mut() = Some(source);
    }

    fn write_session_to(self: &Rc<Self>, name: &str) -> bool {
        let Some(path) = self.session_file(name) else {
            return false;
        };
        let windows = self.window_list();
        if windows.is_empty() {
            return false;
        }
        let focused = windows
            .iter()
            .position(|window| {
                self.last_focused
                    .borrow()
                    .upgrade()
                    .is_some_and(|open| Rc::ptr_eq(&open, window))
            })
            .unwrap_or(0);
        let session = Session {
            focused_window: focused,
            windows: windows
                .iter()
                .map(|window| window.session_state())
                .collect(),
        };
        match session::save(&path, &session) {
            Ok(()) => {
                crate::log!(
                    "session",
                    "saved {name} ({} windows, {} views)",
                    session.windows.len(),
                    session.view_count()
                );
                true
            }
            Err(error) => {
                self.toast_active(&format!("Cannot save the session: {error}"));
                crate::log!("session", "cannot write {}: {error}", path.display());
                false
            }
        }
    }

    fn toast_active(&self, text: &str) {
        if let Some(window) = self.active_window() {
            window.toast(text);
        }
    }

    /// `session.save-as`: copy the working session to a new name and switch.
    pub fn session_save_as(self: &Rc<Self>, name: &str) {
        let name = name.trim();
        if !session::valid_name(name) {
            self.toast_active("A session name can't be empty or contain “/”.");
            return;
        }
        if name == self.session_name() {
            return;
        }
        if self.session_file(name).is_some_and(|path| path.exists()) {
            self.toast_active(&format!("A session named “{name}” already exists."));
            return;
        }
        if self.write_session_to(name) {
            self.set_session_name(name);
            crate::log!("session", "switched to new session {name}");
        }
    }

    /// `session.rename`: rename the session in use, or `from` when the picker
    /// names another one.
    pub fn session_rename(self: &Rc<Self>, from: Option<&str>, name: &str) {
        let name = name.trim();
        if !session::valid_name(name) {
            self.toast_active("A session name can't be empty or contain “/”.");
            return;
        }
        let old = from.unwrap_or("").to_string();
        let old = if old.is_empty() {
            self.session_name()
        } else {
            old
        };
        if name == old {
            return;
        }
        let Some(old_path) = self.session_file(&old) else {
            return;
        };
        let Some(new_path) = self.session_file(name) else {
            return;
        };
        if new_path.exists() {
            self.toast_active(&format!("A session named “{name}” already exists."));
            return;
        }
        if old_path.exists()
            && let Err(error) = std::fs::rename(&old_path, &new_path)
        {
            self.toast_active(&format!("Cannot rename the session: {error}"));
            return;
        }
        if old == self.session_name() {
            self.set_session_name(name);
        }
        crate::log!("session", "renamed {old} to {name}");
    }

    /// `session.delete`: ask, then remove a session that is not in use.
    pub fn session_delete_ask(self: &Rc<Self>, name: &str) {
        let name = name.trim();
        if name == self.session_name() {
            self.toast_active("The session in use can't be deleted.");
            return;
        }
        let Some(path) = self.session_file(name) else {
            return;
        };
        if !path.exists() {
            self.toast_active(&format!("There is no session named “{name}”."));
            return;
        }
        let Some(parent) = self.active_window() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&format!("Delete the session “{name}”?")),
            Some("Its saved windows and files will be forgotten. The files themselves stay."),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let label = name.to_string();
        dialog.choose(
            Some(parent.gtk_window()),
            None::<&gio::Cancellable>,
            move |response| {
                if response.as_str() != "delete" {
                    return;
                }
                match std::fs::remove_file(&path) {
                    Ok(()) => crate::log!("session", "deleted {label}"),
                    Err(error) => crate::log!("session", "cannot delete {label}: {error}"),
                }
            },
        );
    }

    /// `session.open`: save-check every window, close them, then restore the
    /// other session.
    pub fn session_open(self: &Rc<Self>, name: &str) {
        let name = name.trim();
        if !session::valid_name(name) {
            self.toast_active("A session name can't be empty or contain “/”.");
            return;
        }
        if name == self.session_name() {
            return;
        }
        if self.window_list().is_empty() {
            self.set_session_name(name);
            self.ensure_started(true);
            return;
        }
        let windows = self.window_list();
        self.check_windows_for_switch(windows, 0, name.to_string());
    }

    fn check_windows_for_switch(
        self: &Rc<Self>,
        windows: Vec<Rc<EditorWindow>>,
        index: usize,
        name: String,
    ) {
        if index >= windows.len() {
            self.finish_session_switch(windows, name);
            return;
        }
        let state = self.clone();
        let window = windows[index].clone();
        // Closed while another window was asking. Nobody could answer it.
        if !self.is_open(&window) {
            self.check_windows_for_switch(windows, index + 1, name);
            return;
        }
        window.session_check(Box::new(move |ok| {
            if !ok {
                crate::log!("session", "switch to {name} cancelled");
                return;
            }
            state.check_windows_for_switch(windows, index + 1, name);
        }));
    }

    fn finish_session_switch(self: &Rc<Self>, windows: Vec<Rc<EditorWindow>>, name: String) {
        // The old session as it is after the questions. It mustn't lose its
        // windows as they close, so from here on nothing is saved. Not before:
        // a question that is never answered would stop the saving for good.
        self.save_session_now();
        self.session_switching.set(true);
        for window in windows {
            window.finish_session_switch();
        }
        self.session_switching.set(false);
        self.set_session_name(&name);
        crate::log!("session", "switching to {name}");
        self.restore_current_session();
    }

    /// Every action is a named command; these app actions only build the
    /// invocation, and the config's accelerator strings are installed here.
    /// Commands with arguments (the scheme chooser and drag reorder) have no
    /// action: their menus and gestures build the invocation directly.
    fn install_actions(self: &Rc<Self>) {
        for command in command::COMMANDS
            .iter()
            .filter(|command| command.args.is_empty())
        {
            let action_name = action_name(command.name);
            let action = gio::SimpleAction::new(&action_name, None);
            let state = self.clone();
            let invoked = command.name.to_string();
            action.connect_activate(move |_, _| {
                state.dispatch(Caller::Hotkey, Invocation::new(&invoked));
            });
            self.application.add_action(&action);
        }
        #[cfg(debug_assertions)]
        {
            // A Broadway/live-run hook for the session dialogs that cannot be
            // driven without pointer or keyboard input.
            let action = gio::SimpleAction::new("session-test", Some(glib::VariantTy::STRING));
            let state = self.clone();
            action.connect_activate(move |_, parameter| {
                let Some(text) = parameter.and_then(|value| value.get::<String>()) else {
                    return;
                };
                let (verb, argument) = text.split_once(':').unwrap_or((text.as_str(), ""));
                crate::log!("session", "debug action {verb} {argument:?}");
                match verb {
                    "save-as" => state.session_save_as(argument),
                    "open" => state.session_open(argument),
                    "rename" => state.session_rename(None, argument),
                    "delete" => state.session_delete_ask(argument),
                    "save" => state.save_session_now(),
                    "manage" => {
                        if let Some(window) = state.active_window() {
                            crate::session_picker::manage(&state, &window);
                        }
                    }
                    _ => crate::log!("session", "unknown debug action {verb:?}"),
                }
            });
            self.application.add_action(&action);
        }
        #[cfg(debug_assertions)]
        {
            // The Broadway live run cannot click: these drive M2e's Settings
            // and shortcut writes through the same state methods the dialog
            // and the commands use.
            let action = gio::SimpleAction::new("settings-test", Some(glib::VariantTy::STRING));
            let state = self.clone();
            action.connect_activate(move |_, parameter| {
                let Some(text) = parameter.and_then(|value| value.get::<String>()) else {
                    return;
                };
                crate::log!("settings", "debug action {text}");
                if text == "open" {
                    if let Some(window) = state.active_window() {
                        crate::settings::show(&window);
                    }
                    return;
                }
                if let Some(name) = text.strip_prefix("page:") {
                    if let Some(window) = state.active_window() {
                        crate::settings::show_on(&window, Some(name));
                    }
                    return;
                }
                if let Some(rest) = text.strip_prefix("shortcut:") {
                    let (command, accelerator) = rest.split_once('=').unwrap_or((rest, ""));
                    if !command.is_empty() && !accelerator.is_empty() {
                        state.set_shortcut(accelerator, command);
                    }
                    return;
                }
                if let Some(accelerator) = text.strip_prefix("remove:") {
                    state.remove_shortcut(accelerator);
                    return;
                }
                if text == "reset-all" {
                    state.reset_all_shortcuts();
                    return;
                }
                if let Some(mode) = text.strip_prefix("title-bar:") {
                    state.set_title_bar(mode);
                    return;
                }
                if let Some(value) = text.strip_prefix("restore:") {
                    state.set_restore_session(value == "on");
                }
            });
            self.application.add_action(&action);
        }
        self.apply_shortcuts();
    }

    /// Install the configured accelerators, leaving the Vim-owned keys alone
    /// while Vim mode is on.
    fn apply_shortcuts(&self) {
        // A capture owns the keyboard: do not reinstall the accelerators it
        // just cleared (M2e r2).
        if self.accelerators_suspended.get() {
            return;
        }
        let vim = self.config.borrow().vim_mode;
        for command in command::COMMANDS
            .iter()
            .filter(|command| command.args.is_empty())
        {
            let action = format!("app.{}", action_name(command.name));
            // Rename belongs to editor views. The tree owns its F2 command.
            if command.name == "lsp.rename" {
                continue;
            }
            let accelerators: Vec<String> = self
                .config
                .borrow()
                .accelerators(command.name)
                .into_iter()
                .filter(|accelerator| !(vim && vim_takes(accelerator)))
                .collect();
            let refs: Vec<&str> = accelerators.iter().map(String::as_str).collect();
            self.application.set_accels_for_action(&action, &refs);
            if !refs.is_empty() {
                crate::log!("shortcut", "{} is {}", command.name, refs.join(", "));
            }
        }
    }

    pub(crate) fn rename_accelerator(
        &self,
        key: gtk::gdk::Key,
        modifiers: gtk::gdk::ModifierType,
    ) -> bool {
        if self.accelerators_suspended.get() {
            return false;
        }
        let config = self.config.borrow();
        let modifiers = modifiers & gtk::accelerator_get_default_mod_mask();
        config.accelerators("lsp.rename").iter().any(|accelerator| {
            !(config.vim_mode && vim_takes(accelerator))
                && gtk::accelerator_parse(accelerator).is_some_and(|(expected, mask)| {
                    expected.to_lower() == key.to_lower() && mask == modifiers
                })
        })
    }

    /// Clear every application accelerator while a shortcut row is capturing.
    /// GTK runs the application's accelerators before the Settings dialog's
    /// Capture-phase key controller, so a bound key such as F9 would run its
    /// command instead of reaching the capture (M2e r2).
    pub fn suspend_shortcuts(&self) {
        if self.accelerators_suspended.replace(true) {
            return;
        }
        for command in command::COMMANDS
            .iter()
            .filter(|command| command.args.is_empty())
        {
            let action = format!("app.{}", action_name(command.name));
            self.application.set_accels_for_action(&action, &[]);
        }
        crate::log!("shortcuts", "accelerators suspended");
    }

    /// Put the configured accelerators back after a capture ends. Idempotent:
    /// a capture that already restored, or one that never suspended, is a
    /// no-op.
    pub fn restore_shortcuts(&self) {
        if !self.accelerators_suspended.replace(false) {
            return;
        }
        self.apply_shortcuts();
        crate::log!("shortcuts", "accelerators restored");
    }

    pub fn scale(&self) -> f64 {
        self.scale.get()
    }

    /// The live Mango bindings read at start, for the shortcut editor's
    /// warning (M4a).
    pub fn desktop_keys(&self) -> &[gt_core::desktop_keys::KeyBind] {
        &self.desktop_keys
    }

    pub fn set_scale(&self, scale: f64) {
        let scale = (scale.clamp(MIN_SCALE, MAX_SCALE) * 100.0).round() / 100.0;
        if (scale - self.scale.get()).abs() < f64::EPSILON {
            return;
        }
        self.scale.set(scale);
        self.config.borrow_mut().scale = scale;
        self.look.set_scale(scale);
        for window in self.window_list() {
            window.set_scale(scale);
        }
        crate::log!("scale", "{scale:.2}");
        self.with_path(|path| config::write_scale(path, scale));
    }

    pub fn ui_text_size(&self) -> f64 {
        self.look.ui_text_size()
    }

    pub fn set_ui_text_size(&self, size: f64) {
        let size = (size.clamp(MIN_UI_TEXT_SIZE, MAX_UI_TEXT_SIZE) * 100.0).round() / 100.0;
        if (size - self.look.ui_text_size()).abs() < f64::EPSILON {
            return;
        }
        self.config.borrow_mut().ui_text_size = size;
        self.look.set_ui_text_size(size);
        for window in self.window_list() {
            window.ui_text_changed();
        }
        crate::log!("scale", "ui text {size:.2}");
        self.with_path(|path| config::write_ui_text_size(path, size));
    }

    pub fn set_editor_zoom(&self, zoom: f64) {
        let zoom = (zoom.clamp(MIN_EDITOR_ZOOM, MAX_EDITOR_ZOOM) * 100.0).round() / 100.0;
        if (zoom - self.look.editor_zoom()).abs() < f64::EPSILON {
            return;
        }
        self.config.borrow_mut().editor_zoom = zoom;
        self.look.set_editor_zoom(zoom);
        for window in self.window_list() {
            window.preview_style_changed();
        }
        crate::log!("zoom", "editor text {zoom:.2}");
        self.with_path(|path| config::write_editor_zoom(path, zoom));
    }

    pub fn split_gap(&self) -> u32 {
        self.config.borrow().split_gap
    }

    pub fn opacity(&self) -> f64 {
        self.look.opacity()
    }

    /// Apply and persist the window opacity. The value is clamped to the
    /// config's range and rounded to the slider's 5 % step.
    ///
    /// The save decision compares with the *saved* config value, not with the
    /// look: a slider drag has already previewed the new value into the look,
    /// and only the debounced command writes it.
    pub fn set_opacity(&self, value: f64) {
        let opacity = round_opacity(value);
        let saved = self.config.borrow().opacity;
        let change = opacity_change(opacity, saved, self.look.opacity());
        if !change.show && !change.save {
            return;
        }
        if change.save {
            self.config.borrow_mut().opacity = opacity;
            self.with_path(|path| config::write_opacity(path, opacity));
        }
        if change.show {
            self.look.set_opacity(opacity);
            for window in self.window_list() {
                window.set_opacity(opacity);
            }
        }
        crate::log!("opacity", "{opacity:.2}");
    }

    /// The slider's live drag: every window follows at once, but the config
    /// is written only when the change settles (`view.set-opacity`).
    pub fn preview_opacity(&self, value: f64) {
        let opacity = round_opacity(value);
        if (opacity - self.look.opacity()).abs() < f64::EPSILON {
            return;
        }
        self.look.set_opacity(opacity);
        for window in self.window_list() {
            window.set_opacity(opacity);
        }
    }

    pub fn reading_colors(&self) -> String {
        self.look.reading_colors()
    }

    /// Switch the editor's reading colours. `theme` restores `color_scheme`;
    /// `gray` and `paper` keep it selected but inactive until then.
    pub fn set_reading_colors(&self, value: &str) {
        if !READING_COLORS.contains(&value) {
            crate::log!(
                "command",
                "reading colours {value:?} is not one of {READING_COLORS:?}"
            );
            return;
        }
        if self.look.reading_colors() == value {
            return;
        }
        self.config.borrow_mut().reading_colors = value.to_string();
        self.look.set_reading_colors(value);
        self.with_path(|path| config::write_string(path, "reading_colors", value));
        crate::log!("scheme", "reading colours {value}");
    }

    pub fn cycle_reading_colors(&self) {
        let current = self.look.reading_colors();
        let index = READING_COLORS
            .iter()
            .position(|value| *value == current)
            .unwrap_or(0);
        let next = READING_COLORS[(index + 1) % READING_COLORS.len()];
        self.set_reading_colors(next);
    }

    pub fn title_bar_mode(&self) -> gt_core::config::TitleBarMode {
        self.config.borrow().title_bar
    }

    /// Save the title-bar choice. A window's type cannot change after it is
    /// built, so this applies to windows opened afterwards (the Settings page
    /// says so and offers no reopen, following Gimbal Files' choice).
    pub fn set_title_bar(&self, value: &str) {
        let Some(mode) = gt_core::config::TitleBarMode::parse(value) else {
            crate::log!("command", "title bar {value:?} is not gimbal or desktop");
            return;
        };
        if self.config.borrow().title_bar == mode {
            return;
        }
        self.config.borrow_mut().title_bar = mode;
        self.with_path(|path| config::write_title_bar(path, mode));
        crate::log!("title-bar", "{} applies to new windows", mode.as_str());
    }

    /// The Settings toggle. Sessions keep saving either way; only the start
    /// changes.
    pub fn set_restore_session(&self, value: bool) {
        if self.config.borrow().restore_session == value {
            return;
        }
        self.config.borrow_mut().restore_session = value;
        self.with_path(|path| config::write_bool(path, "restore_session", value));
        crate::log!(
            "session",
            "restoring the last session at start is {}",
            if value { "on" } else { "off" }
        );
    }

    pub fn set_trim_trailing_spaces(&self, value: bool) {
        if self.config.borrow().trim_trailing_spaces == value {
            return;
        }
        self.config.borrow_mut().trim_trailing_spaces = value;
        self.with_path(|path| config::write_bool(path, "trim_trailing_spaces", value));
        crate::log!("file", "trim trailing spaces on save is {value}");
    }

    pub fn set_final_newline(&self, value: Option<bool>) {
        if self.config.borrow().final_newline == value {
            return;
        }
        self.config.borrow_mut().final_newline = value;
        self.with_path(|path| config::write_tri_state(path, "final_newline", value));
        let text = match value {
            None => "auto",
            Some(true) => "on",
            Some(false) => "off",
        };
        crate::log!("file", "final newline on save is {text}");
    }

    /// Set word wrap from the three-way choice. `view.word-wrap` still cycles.
    pub fn set_word_wrap(&self, value: &str) {
        let value = match value {
            "auto" => None,
            "on" => Some(true),
            "off" => Some(false),
            _ => {
                crate::log!("command", "word wrap {value:?} is not auto, on or off");
                return;
            }
        };
        if self.config.borrow().word_wrap == value {
            return;
        }
        self.config.borrow_mut().word_wrap = value;
        self.with_path(|path| config::write_word_wrap(path, value));
        self.apply_editor_options();
    }

    /// Set or clear one font override. `None` returns to the desktop's font.
    pub fn set_font(&self, editor: bool, family: Option<&str>) {
        let family = family.map(str::trim).filter(|family| !family.is_empty());
        {
            let mut config = self.config.borrow_mut();
            if editor {
                config.editor_font = family.map(str::to_string);
            } else {
                config.font = family.map(str::to_string);
            }
        }
        let key = if editor { "editor_font" } else { "font" };
        self.with_path(|path| config::write_font(path, key, family));
        if editor {
            self.look.set_editor_font(family);
        } else {
            self.look.set_font(family);
        }
        for window in self.window_list() {
            window.preview_style_changed();
        }
        crate::log!(
            "look",
            "{} font: {}",
            if editor { "editor" } else { "interface" },
            family.unwrap_or("desktop default")
        );
    }

    /// The master spell-check switch. Per-file-type entries stay as they are.
    pub fn set_spelling_enabled(&self, value: bool) {
        if self.config.borrow().spelling == value {
            return;
        }
        self.config.borrow_mut().spelling = value;
        self.with_path(|path| config::write_bool(path, "spelling", value));
        for window in self.window_list() {
            window.apply_spelling_options();
        }
        crate::log!(
            "spell",
            "spell check is {}",
            if value { "on" } else { "off" }
        );
    }

    /// The default libspelling language; `None` is the provider's own default.
    pub fn set_default_spelling_language(&self, language: Option<&str>) {
        let language = language.map(str::trim).filter(|code| !code.is_empty());
        let saved = language.unwrap_or("").to_string();
        if self.config.borrow().spelling_language == saved {
            return;
        }
        self.with_path(|path| config::write_string(path, "spelling_language", &saved));
        self.config.borrow_mut().spelling_language = saved;
        for window in self.window_list() {
            window.apply_spelling_options();
        }
        crate::log!(
            "spell",
            "default language: {}",
            language.unwrap_or("the provider's default")
        );
    }

    /// `shortcut.set`: bind one accelerator to `command`, taking it from any
    /// command that already has it (Gimbal Files' Replace).
    pub fn set_shortcut(self: &Rc<Self>, accelerator: &str, command: &str) {
        if !command::is_bindable(command) {
            crate::log!("shortcut", "{command} is not bindable");
            return;
        }
        let mut shortcuts = self.config.borrow().shortcuts.clone();
        for (name, accelerators) in shortcuts.iter_mut() {
            accelerators.retain(|existing| !same_accelerator(existing, accelerator));
            if name == command && !accelerators.iter().any(|existing| existing == accelerator) {
                accelerators.push(accelerator.to_string());
            }
        }
        if !shortcuts.contains_key(command) {
            // The command still used its defaults: remove the captured key
            // from those defaults by writing the whole list explicitly.
            let mut accelerators = self.config.borrow().accelerators(command);
            accelerators.retain(|existing| !same_accelerator(existing, accelerator));
            accelerators.push(accelerator.to_string());
            shortcuts.insert(command.to_string(), accelerators);
        }
        // A default owner is not in the map yet: take the key from it too,
        // writing its remaining defaults explicitly.
        for name in command::bindable_commands() {
            if name == command || shortcuts.contains_key(name) {
                continue;
            }
            let defaults = self.config.borrow().accelerators(name);
            if defaults
                .iter()
                .any(|existing| same_accelerator(existing, accelerator))
            {
                let kept: Vec<String> = defaults
                    .into_iter()
                    .filter(|existing| !same_accelerator(existing, accelerator))
                    .collect();
                shortcuts.insert(name.to_string(), kept);
            }
        }
        self.write_shortcuts(shortcuts);
    }

    /// `shortcut.remove`: remove one accelerator from whichever command has it.
    /// The command keeps an explicit empty list, so its default key does not
    /// come back on the next start.
    pub fn remove_shortcut(self: &Rc<Self>, accelerator: &str) {
        let mut shortcuts = self.config.borrow().shortcuts.clone();
        for accelerators in shortcuts.values_mut() {
            accelerators.retain(|existing| !same_accelerator(existing, accelerator));
        }
        for name in command::bindable_commands() {
            if shortcuts.contains_key(name) {
                continue;
            }
            let accelerators = self.config.borrow().accelerators(name);
            if accelerators
                .iter()
                .any(|existing| same_accelerator(existing, accelerator))
            {
                let kept: Vec<String> = accelerators
                    .into_iter()
                    .filter(|existing| !same_accelerator(existing, accelerator))
                    .collect();
                shortcuts.insert(name.to_string(), kept);
            }
        }
        self.write_shortcuts(shortcuts);
    }

    /// `shortcut.reset`: drop one command's entry, so its defaults apply.
    pub fn reset_shortcut(self: &Rc<Self>, command: &str) {
        if !command::is_bindable(command) {
            crate::log!("shortcut", "{command} is not bindable");
            return;
        }
        if !self.config.borrow().shortcuts.contains_key(command) {
            return;
        }
        let mut shortcuts = self.config.borrow().shortcuts.clone();
        shortcuts.remove(command);
        self.write_shortcuts(shortcuts);
    }

    /// `shortcut.reset-all`: every bindable command back to its defaults.
    /// Hand-written entries for commands the editor does not list stay.
    pub fn reset_all_shortcuts(self: &Rc<Self>) {
        let mut shortcuts = self.config.borrow().shortcuts.clone();
        let bindable = command::bindable_commands();
        shortcuts.retain(|name, _| !bindable.contains(&name.as_str()));
        self.write_shortcuts(shortcuts);
        crate::log!("shortcut", "reset every bindable command to its defaults");
    }

    fn write_shortcuts(
        self: &Rc<Self>,
        shortcuts: std::collections::BTreeMap<String, Vec<String>>,
    ) {
        self.config.borrow_mut().shortcuts = shortcuts.clone();
        self.with_path(|path| config::write_shortcuts(path, &shortcuts));
        self.apply_shortcuts();
    }

    pub fn set_split_gap(&self, gap: u32) {
        let gap = gap.min(MAX_SPLIT_GAP);
        if gap == self.split_gap() {
            return;
        }
        self.config.borrow_mut().split_gap = gap;
        for window in self.window_list() {
            window.split_gap_changed();
        }
        crate::log!("split", "pane gap {gap} px");
        self.with_path(|path| config::write_split_gap(path, gap));
    }

    pub fn register_window(&self, window: &Rc<EditorWindow>) {
        self.windows.borrow_mut().push(window.clone());
        if self.last_focused.borrow().upgrade().is_none() {
            *self.last_focused.borrow_mut() = Rc::downgrade(window);
        }
    }

    /// The window's `close-request` handler calls this once the close is
    /// certain; the `destroy` handler may repeat it harmlessly.
    pub fn unregister_window(&self, window: &gtk::ApplicationWindow) {
        // Saving the last window must happen while it is still in the list;
        // the empty workspace rule then leaves that file alone afterwards.
        if self.windows.borrow().len() <= 1
            && !self.session_ending.get()
            && !self.session_restoring.get()
            && !self.session_switching.get()
        {
            self.save_session_now();
        }
        let removed = {
            let mut windows = self.windows.borrow_mut();
            forget_where(&mut windows, |open| open.gtk_window() == window)
        };
        {
            let mut focused = self.last_focused.borrow_mut();
            if focused
                .upgrade()
                .is_some_and(|open| open.gtk_window() == window)
            {
                *focused = Weak::new();
            }
        }
        if removed {
            let open = self.windows.borrow().len();
            crate::log!("window", "closed ({open} open)");
            // A window close is a session save point. With no windows left the
            // empty workspace leaves the previous file alone, so the last
            // layout is still there on the next start.
            if !self.session_ending.get()
                && !self.session_restoring.get()
                && !self.session_switching.get()
            {
                self.save_session_now();
            }
        }
    }

    /// The window that last had focus, so a second launch opens there even
    /// when the terminal that started it holds focus now.
    pub fn note_focused(&self, window: &Rc<EditorWindow>) {
        *self.last_focused.borrow_mut() = Rc::downgrade(window);
    }

    /// A new window with its untitled tab (or the recovered buffers, for the
    /// first window after a crash).
    pub fn new_window(self: &Rc<Self>) -> Rc<EditorWindow> {
        let window = EditorWindow::new(self, &self.application);
        self.register_window(&window);
        window.present();
        crate::log_verbose!("window", "presented a new window");
        window
    }

    /// Raise the last focused window, restoring the working session on the
    /// first activation; with no session, open one window.
    pub fn show_window(self: &Rc<Self>) {
        self.ensure_started(true);
        match self.active_window() {
            Some(window) => window.present(),
            None => {
                self.new_window();
            }
        }
    }

    /// Open command-line files as tabs in the focused window (or a new one).
    /// The returned tab ids let `--wait` follow those tabs.
    pub fn open_files(self: &Rc<Self>, files: &[OpenRequest], new_window: bool) -> Vec<u64> {
        self.open_with_project(files, None, new_window)
    }

    /// Open a project folder first, then the files, in one window. This is the
    /// command line's `gimbal-text <folder> [file…]` path.
    pub fn open_with_project(
        self: &Rc<Self>,
        files: &[OpenRequest],
        folder: Option<PathBuf>,
        new_window: bool,
    ) -> Vec<u64> {
        // File and folder arguments restore the session first and then open
        // into its focused window. `--new-window` never restores.
        self.ensure_started(!new_window);
        let window = if new_window {
            self.new_window()
        } else {
            match self.active_window() {
                Some(window) => {
                    window.present();
                    window
                }
                None => self.new_window(),
            }
        };
        if let Some(folder) = folder {
            window.open_project(&folder);
        }
        let mut tabs = Vec::new();
        for file in files {
            let admin = file.path.to_str().and_then(paths::admin_path);
            let tab = match admin {
                Some(path) => window.open_admin_path_at(&path, file.line, file.column),
                None => window.open_path_at(&file.path, file.line, file.column),
            };
            if let Some(tab) = tab {
                tabs.push(tab);
            }
        }
        crate::log!(
            "open",
            "opened {} file(s) in a {} window",
            files.len(),
            if new_window { "new" } else { "focused" }
        );
        tabs
    }

    /// A new tab's identity for `--wait`; never reused in one process.
    pub fn next_tab_id(&self) -> u64 {
        let id = self.next_tab_id.get() + 1;
        self.next_tab_id.set(id);
        id
    }

    /// Remember a `--wait` and return at once. GIO keeps the launching process
    /// alive until [`finish_waiter`] sets the exit status and calls `done()`;
    /// holding the application keeps the primary alive for as long as any tab
    /// is still followed. There is no nested main loop, so two waiters finish
    /// in the order their tabs close.
    pub fn wait_for_tabs(
        self: &Rc<Self>,
        tabs: Vec<u64>,
        command_line: &gio::ApplicationCommandLine,
    ) {
        if tabs.is_empty() {
            return;
        }
        let waiter = Rc::new(Waiter {
            tabs: RefCell::new(tabs),
            command_line: command_line.clone(),
            _hold: self.application.hold(),
        });
        crate::log!(
            "wait",
            "waiting for {} tab(s) to close",
            waiter.tabs.borrow().len()
        );
        self.waiters.borrow_mut().push(waiter);
    }

    /// One tab went away, closing with its window or by a command. Finish every
    /// `--wait` whose set is now empty.
    pub fn tab_closed(&self, id: u64) {
        let mut finished = Vec::new();
        {
            let mut waiters = self.waiters.borrow_mut();
            let mut index = 0;
            while index < waiters.len() {
                let empty = {
                    let mut tabs = waiters[index].tabs.borrow_mut();
                    tabs.retain(|tab| *tab != id);
                    tabs.is_empty()
                };
                if empty {
                    finished.push(waiters.remove(index));
                } else {
                    index += 1;
                }
            }
        }
        for waiter in finished {
            finish_waiter(waiter);
        }
    }

    /// `app.quit` finishes every waiter still pending, the same way a tab
    /// close does.
    fn cancel_waiters(&self) {
        let waiters = std::mem::take(&mut *self.waiters.borrow_mut());
        for waiter in waiters {
            finish_waiter(waiter);
        }
    }

    /// Whether the session manager is ending the session (logout, shutdown).
    pub fn session_ending(&self) -> bool {
        self.session_ending.get()
    }

    /// Ctrl+Q and ☰ → Quit: ask each window in turn, stopping at the first
    /// Cancel, and only then quit. Each window follows the same close rules as
    /// its ✕ button.
    fn quit(self: &Rc<Self>) {
        let windows = self.window_list();
        self.save_session_now();
        crate::log!("window", "quit asked across {} window(s)", windows.len());
        self.quit_windows(windows, 0);
    }

    fn quit_windows(self: &Rc<Self>, windows: Vec<Rc<EditorWindow>>, index: usize) {
        if index >= windows.len() {
            self.cancel_waiters();
            self.lsp.borrow_mut().stop_all();
            std::thread::sleep(Duration::from_millis(500));
            self.application.quit();
            return;
        }
        let window = windows[index].clone();
        if !self.is_open(&window) {
            self.quit_windows(windows, index + 1);
            return;
        }
        let state = self.clone();
        window.request_close(Box::new(move || state.quit_windows(windows, index + 1)));
    }

    /// Nothing is saved to a session now.
    #[cfg(test)]
    pub(crate) fn session_is_held(&self) -> bool {
        self.session_switching.get()
    }

    pub(crate) fn is_open(&self, window: &Rc<EditorWindow>) -> bool {
        self.windows
            .borrow()
            .iter()
            .any(|open| Rc::ptr_eq(open, window))
    }

    pub fn apply_editor_options(&self) {
        for window in self.window_list() {
            window.apply_editor_options();
        }
    }

    pub fn apply_style_scheme(&self) {
        for window in self.window_list() {
            window.apply_style_scheme();
        }
    }

    pub(crate) fn window_list(&self) -> Vec<Rc<EditorWindow>> {
        // Closed windows unregister from their `destroy` handler, so every
        // entry here is still open.
        self.windows.borrow().clone()
    }

    fn active_window(&self) -> Option<Rc<EditorWindow>> {
        let windows = self.window_list();
        // The last focused window may have closed between the two steps.
        if let Some(focused) = self.last_focused.borrow().upgrade()
            && windows.iter().any(|window| Rc::ptr_eq(window, &focused))
        {
            return Some(focused);
        }
        windows
            .iter()
            .find(|window| window.gtk_window().is_active())
            .cloned()
            .or_else(|| windows.last().cloned())
    }

    fn with_path(&self, write: impl FnOnce(&Path) -> std::io::Result<()>) {
        if let Some(path) = &self.config_path
            && let Err(error) = write(path)
        {
            crate::log!("config", "cannot write {}: {error}", path.display());
        }
    }

    fn set_color_scheme(&self, id: &str) {
        {
            let mut config = self.config.borrow_mut();
            config.color_scheme = id.to_string();
        }
        self.with_path(|path| config::write_string(path, "color_scheme", id));
        self.look.set_color_scheme(id);
    }

    fn toggle_bool(&self, key: &'static str, field: fn(&mut Config) -> &mut bool) {
        let value = {
            let mut config = self.config.borrow_mut();
            let slot = field(&mut config);
            *slot = !*slot;
            *slot
        };
        self.with_path(|path| config::write_bool(path, key, value));
        self.apply_editor_options();
    }

    /// Persist the sidebar's open/closed state. Each window keeps its own
    /// in-memory state; the config holds the last one the user chose.
    pub fn set_sidebar_visible(&self, visible: bool) {
        if self.config.borrow().sidebar_visible == visible {
            return;
        }
        self.config.borrow_mut().sidebar_visible = visible;
        self.with_path(|path| config::write_bool(path, "sidebar_visible", visible));
    }

    /// Persist a dragged sidebar width in design pixels.
    pub fn set_sidebar_width(&self, width: u32) {
        let width = width.clamp(config::MIN_SIDEBAR_WIDTH, config::MAX_SIDEBAR_WIDTH);
        if self.config.borrow().sidebar_width == width {
            return;
        }
        self.config.borrow_mut().sidebar_width = width;
        self.with_path(|path| config::write_sidebar_width(path, width));
    }

    /// The ☰ toggle. Every window's sidebar follows the one setting.
    fn toggle_show_ignored(&self) {
        let value = {
            let mut config = self.config.borrow_mut();
            config.show_ignored = !config.show_ignored;
            config.show_ignored
        };
        self.with_path(|path| config::write_bool(path, "show_ignored", value));
        for window in self.window_list() {
            window.show_ignored_changed();
        }
        crate::log!(
            "project",
            "ignored files are {}",
            if value { "shown" } else { "hidden" }
        );
    }

    fn cycle_word_wrap(&self) {
        let value = {
            let mut config = self.config.borrow_mut();
            config.word_wrap = match config.word_wrap {
                None => Some(true),
                Some(true) => Some(false),
                Some(false) => None,
            };
            config.word_wrap
        };
        self.with_path(|path| config::write_word_wrap(path, value));
        self.apply_editor_options();
    }

    fn toggle_vim_mode(&self) {
        let on = {
            let mut config = self.config.borrow_mut();
            config.vim_mode = !config.vim_mode;
            config.vim_mode
        };
        self.with_path(|path| config::write_bool(path, "vim_mode", on));
        for window in self.window_list() {
            window.set_vim_mode(on);
        }
        self.apply_shortcuts();
        crate::log!(
            "vim",
            "mode {}; Ctrl+W, Ctrl+I, Ctrl+H, Ctrl+G and Ctrl+Shift+G {}",
            if on { "on" } else { "off" },
            if on {
                "go to Vim"
            } else {
                "are app shortcuts again"
            }
        );
    }

    /// Turn spell check on or off for the active tab's file type. On writes a
    /// language code; off writes `[spelling_files] <type> = "off"`.
    fn toggle_spelling(self: &Rc<Self>, window: &Rc<EditorWindow>) {
        let language_id = window.current_language_id();
        let key = language_id.clone().unwrap_or_else(|| "text".to_string());
        let enabled = self
            .config
            .borrow()
            .spelling_enabled_for(language_id.as_deref());
        let value = if enabled {
            config::SPELLING_OFF.to_string()
        } else {
            self.config
                .borrow()
                .spelling_language_for(language_id.as_deref())
                .or_else(crate::spell::default_language)
                .unwrap_or_else(|| "en_US".to_string())
        };
        self.config
            .borrow_mut()
            .spelling_files
            .insert(key.clone(), value.clone());
        self.with_path(|path| config::write_spelling_file(path, &key, &value));
        for window in self.window_list() {
            window.apply_spelling_options();
        }
        crate::log!(
            "spell",
            "{} for {} ({value})",
            if enabled { "off" } else { "on" },
            if key.is_empty() { "untitled" } else { &key }
        );
    }

    fn set_spelling_language(self: &Rc<Self>, window: &Rc<EditorWindow>, language: &str) {
        let key = window
            .current_language_id()
            .unwrap_or_else(|| "text".to_string());
        self.config
            .borrow_mut()
            .spelling_files
            .insert(key.clone(), language.to_string());
        self.with_path(|path| config::write_spelling_file(path, &key, language));
        for window in self.window_list() {
            window.apply_spelling_options();
        }
        crate::log!(
            "spell",
            "{} uses {language}",
            if key.is_empty() { "untitled" } else { &key }
        );
    }

    /// Run one validated command. `caller` is logged so a bad shortcut
    /// binding is easy to tell from a menu click.
    pub fn dispatch(self: &Rc<Self>, caller: Caller, invocation: Invocation) {
        match command::validate(&invocation) {
            Ok(spec) => {
                crate::log_verbose!("command", "{caller} ran {} ({})", spec.name, spec.summary)
            }
            Err(error) => {
                crate::log!("command", "{caller}: {error}");
                return;
            }
        }
        if command::acts_on_text(invocation.name())
            && let Some(window) = self.active_window()
        {
            window.show_current_source();
        }
        match invocation.name() {
            "app.quit" => {
                crate::log!("command", "{caller} quits");
                self.quit();
            }
            "window.new" => {
                self.new_window();
            }
            "session.manage" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                crate::session_picker::manage(self, &window);
            }
            "session.save-as" | "session.open" | "session.rename" | "session.delete" => {
                let Some(ArgValue::Text(name)) = invocation.get("name") else {
                    crate::log!("command", "{caller}: {} has no name", invocation.name());
                    return;
                };
                let from = match invocation.get("from") {
                    Some(ArgValue::Text(from)) => Some(from.as_str()),
                    _ => None,
                };
                match invocation.name() {
                    "session.save-as" => self.session_save_as(name),
                    "session.open" => self.session_open(name),
                    "session.rename" => self.session_rename(from, name),
                    "session.delete" => self.session_delete_ask(name),
                    _ => {}
                }
            }
            "project.open"
            | "project.open-dialog"
            | "project.close"
            | "project.reveal-active-file"
            | "view.sidebar"
            | "view.focus-sidebar"
            | "tree.open"
            | "tree.open-new-window"
            | "tree.copy-path"
            | "tree.show-in-files"
            | "tree.new-file"
            | "tree.new-folder"
            | "tree.rename"
            | "tree.trash" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                let path = text_argument(&invocation, "path").map(Path::new);
                match invocation.name() {
                    "project.open" => {
                        if let Some(path) = path {
                            window.open_project(path);
                        }
                    }
                    "project.open-dialog" => window.open_project_dialog(),
                    "project.close" => window.close_project(),
                    "project.reveal-active-file" => window.reveal_active_file(),
                    "view.sidebar" => window.toggle_sidebar(true),
                    "view.focus-sidebar" => window.focus_sidebar(),
                    "tree.open" => {
                        if let Some(path) = path {
                            window.tree_open(path);
                        }
                    }
                    "tree.open-new-window" => {
                        if let Some(path) = path {
                            window.tree_open_new_window(path);
                        }
                    }
                    "tree.copy-path" => {
                        if let Some(path) = path {
                            window.copy_path(path);
                        }
                    }
                    "tree.show-in-files" => {
                        if let Some(path) = path {
                            window.show_in_files(path);
                        }
                    }
                    "tree.new-file" => {
                        if let Some(path) = path {
                            window.new_file_dialog(path);
                        }
                    }
                    "tree.new-folder" => {
                        if let Some(path) = path {
                            window.new_folder_dialog(path);
                        }
                    }
                    "tree.rename" => {
                        if let Some(path) = path {
                            window.rename_dialog(path);
                        }
                    }
                    "tree.trash" => {
                        if let Some(path) = path {
                            window.trash_dialog(path);
                        }
                    }
                    _ => {}
                }
            }
            "view.show-ignored" => self.toggle_show_ignored(),
            "view.scale-up" => self.set_scale(self.scale.get() + SCALE_STEP),
            "view.scale-down" => self.set_scale(self.scale.get() - SCALE_STEP),
            "view.scale-reset" => self.set_scale(1.0),
            "view.ui-text-larger" => self.set_ui_text_size(self.ui_text_size() + UI_TEXT_STEP),
            "view.ui-text-smaller" => self.set_ui_text_size(self.ui_text_size() - UI_TEXT_STEP),
            "view.ui-text-reset" => self.set_ui_text_size(1.0),
            "view.split-gap-larger" => self.set_split_gap(self.split_gap() + SPLIT_GAP_STEP),
            "view.split-gap-smaller" => {
                self.set_split_gap(self.split_gap().saturating_sub(SPLIT_GAP_STEP))
            }
            "view.split-gap-reset" => self.set_split_gap(DEFAULT_SPLIT_GAP),
            "view.set-opacity" => {
                let Some(ArgValue::Decimal(value)) = invocation.get("value") else {
                    crate::log!("command", "{caller}: view.set-opacity has no value");
                    return;
                };
                self.set_opacity(*value);
            }
            "view.opacity-up" => self.set_opacity(self.opacity() + OPACITY_STEP),
            "view.opacity-down" => self.set_opacity(self.opacity() - OPACITY_STEP),
            "view.opacity-reset" => self.set_opacity(DEFAULT_OPACITY),
            "view.reading-colors" => {
                let Some(ArgValue::Text(value)) = invocation.get("value") else {
                    crate::log!("command", "{caller}: view.reading-colors has no value");
                    return;
                };
                self.set_reading_colors(value);
            }
            "view.reading-colors-next" => self.cycle_reading_colors(),
            "view.title-bar" => {
                let Some(ArgValue::Text(value)) = invocation.get("value") else {
                    crate::log!("command", "{caller}: view.title-bar has no value");
                    return;
                };
                self.set_title_bar(value);
            }
            "view.restore-session" => {
                let value = !self.config.borrow().restore_session;
                self.set_restore_session(value);
            }
            "view.trim-trailing-spaces" => {
                let value = !self.config.borrow().trim_trailing_spaces;
                self.set_trim_trailing_spaces(value);
            }
            "view.final-newline" => {
                let Some(ArgValue::Text(value)) = invocation.get("value") else {
                    crate::log!("command", "{caller}: view.final-newline has no value");
                    return;
                };
                let value = match value.as_str() {
                    "auto" => None,
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => {
                        crate::log!("command", "{caller}: final newline {value:?} is invalid");
                        return;
                    }
                };
                self.set_final_newline(value);
            }
            "view.set-word-wrap" => {
                let Some(ArgValue::Text(value)) = invocation.get("value") else {
                    crate::log!("command", "{caller}: view.set-word-wrap has no value");
                    return;
                };
                self.set_word_wrap(value);
            }
            "view.interface-font" | "view.editor-font" => {
                let Some(ArgValue::Text(font)) = invocation.get("font") else {
                    crate::log!("command", "{caller}: {} has no font", invocation.name());
                    return;
                };
                self.set_font(invocation.name() == "view.editor-font", Some(font));
            }
            "view.interface-font-default" => self.set_font(false, None),
            "view.editor-font-default" => self.set_font(true, None),
            "spell.enabled" => {
                let value = !self.config.borrow().spelling;
                self.set_spelling_enabled(value);
            }
            "spell.default-language" => {
                let Some(ArgValue::Text(language)) = invocation.get("language") else {
                    crate::log!(
                        "command",
                        "{caller}: spell.default-language has no language"
                    );
                    return;
                };
                self.set_default_spelling_language(Some(language));
            }
            "spell.default-language-reset" => self.set_default_spelling_language(None),
            "app.settings" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                crate::settings::show(&window);
            }
            "shortcut.set" => {
                let (Some(ArgValue::Text(accelerator)), Some(ArgValue::Text(command))) =
                    (invocation.get("accelerator"), invocation.get("command"))
                else {
                    crate::log!("command", "{caller}: shortcut.set is missing an argument");
                    return;
                };
                self.set_shortcut(accelerator, command);
            }
            "shortcut.remove" => {
                let Some(ArgValue::Text(accelerator)) = invocation.get("accelerator") else {
                    crate::log!("command", "{caller}: shortcut.remove has no accelerator");
                    return;
                };
                self.remove_shortcut(accelerator);
            }
            "shortcut.reset" => {
                let Some(ArgValue::Text(command)) = invocation.get("command") else {
                    crate::log!("command", "{caller}: shortcut.reset has no command");
                    return;
                };
                self.reset_shortcut(command);
            }
            "shortcut.reset-all" => self.reset_all_shortcuts(),
            "view.text-zoom-in" => self.set_editor_zoom(self.look.editor_zoom() + EDITOR_ZOOM_STEP),
            "view.text-zoom-out" => {
                self.set_editor_zoom(self.look.editor_zoom() - EDITOR_ZOOM_STEP)
            }
            "view.text-zoom-reset" => self.set_editor_zoom(1.0),
            "view.line-numbers" => {
                self.toggle_bool("line_numbers", |config| &mut config.line_numbers)
            }
            "view.current-line" => self.toggle_bool("highlight_current_line", |config| {
                &mut config.highlight_current_line
            }),
            "view.bracket-match" => self.toggle_bool("highlight_matching_brackets", |config| {
                &mut config.highlight_matching_brackets
            }),
            "view.auto-indent" => self.toggle_bool("auto_indent", |config| &mut config.auto_indent),
            "view.show-whitespace" => {
                self.toggle_bool("show_whitespace", |config| &mut config.show_whitespace)
            }
            "view.word-wrap" => self.cycle_word_wrap(),
            "view.vim-mode" => self.toggle_vim_mode(),
            "editor.add-cursor-above"
            | "editor.add-cursor-below"
            | "editor.collapse-cursors"
            | "editor.add-next-match"
            | "editor.add-all-matches"
            | "editor.remove-last-cursor"
            | "editor.toggle-block-mode" => {
                let Some(window) = self.active_window() else {
                    crate::log!("cursors", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "editor.add-cursor-above" => window.add_cursor_line(false),
                    "editor.add-cursor-below" => window.add_cursor_line(true),
                    "editor.add-next-match" => window.add_next_match(),
                    "editor.add-all-matches" => window.add_all_matches(),
                    "editor.remove-last-cursor" => window.remove_last_cursor(),
                    "editor.toggle-block-mode" => window.toggle_block_mode(),
                    _ => window.collapse_cursors(),
                }
            }
            "editor.word-completion" => {
                self.toggle_bool("word_completion", |config| &mut config.word_completion)
            }
            "editor.format-on-save" => {
                self.toggle_bool("format_on_save", |config| &mut config.format_on_save)
            }
            "lsp.goto-definition"
            | "lsp.goto-definition-at"
            | "lsp.find-references"
            | "lsp.rename"
            | "lsp.rename-to"
            | "lsp.choose-definition"
            | "navigate.back"
            | "navigate.forward"
            | "editor.format" => {
                let Some(window) = self.active_window() else {
                    return;
                };
                match invocation.name() {
                    "lsp.goto-definition" => window.request_symbol("textDocument/definition", None),
                    "lsp.goto-definition-at" => {
                        if let Some(ArgValue::Number(offset)) = invocation.get("offset") {
                            window.request_symbol("textDocument/definition", Some(*offset as i32));
                        }
                    }
                    "lsp.find-references" => window.request_symbol("textDocument/references", None),
                    "lsp.rename" => window.request_symbol("textDocument/prepareRename", None),
                    "lsp.rename-to" => {
                        if let Some(ArgValue::Text(name)) = invocation.get("name") {
                            window.rename_to(name);
                        }
                    }
                    "lsp.choose-definition" => {
                        if let Some(ArgValue::Number(index)) = invocation.get("index") {
                            window.choose_definition(*index as usize);
                        }
                    }
                    "navigate.back" => window.navigate(false),
                    "navigate.forward" => window.navigate(true),
                    "editor.format" => window.format_document(),
                    _ => unreachable!(),
                }
            }
            "editor.completion-trigger" => {
                let Some(ArgValue::Text(trigger)) = invocation.get("trigger") else {
                    crate::log!(
                        "command",
                        "{caller}: editor.completion-trigger has no trigger"
                    );
                    return;
                };
                let trigger = trigger.clone();
                self.config.borrow_mut().completion_trigger = trigger.clone();
                self.with_path(|path| config::write_string(path, "completion_trigger", &trigger));
                self.apply_editor_options();
            }
            "editor.complete" | "editor.signature-help" | "lsp.hover" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "editor.complete" => window.show_completion(),
                    "editor.signature-help" => window.show_signature_help(),
                    "lsp.hover" => window.hover_at_cursor(),
                    _ => {}
                }
            }
            "view.color-scheme" => {
                let Some(ArgValue::Text(scheme)) = invocation.get("scheme") else {
                    crate::log!("command", "{caller}: view.color-scheme has no scheme");
                    return;
                };
                self.set_color_scheme(scheme);
            }
            "file.open"
            | "file.save"
            | "file.save-as"
            | "file.save-all"
            | "file.save-as-admin"
            | "file.open-as-admin"
            | "file.reload"
            | "file.keep-mine"
            | "file.dismiss-notice"
            | "file.line-ending"
            | "file.reopen-encoding"
            | "file.open-path"
            | "tab.close-discard"
            | "tab.save-and-close"
            | "edit.find"
            | "edit.replace"
            | "edit.find-next"
            | "edit.find-previous"
            | "edit.find-select-all"
            | "edit.replace-one"
            | "edit.replace-all"
            | "edit.find-regex"
            | "edit.find-case"
            | "edit.find-word"
            | "spell.toggle"
            | "spell.language" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "file.open" => window.open_dialog(),
                    "file.open-path" => {
                        if let Some(ArgValue::Text(path)) = invocation.get("path") {
                            // Gimbal Files' "Open as Administrator" sends
                            // `admin:///…`; the helper reads it when needed.
                            if let Some(path) = paths::admin_path(path) {
                                window.open_admin_path(&path);
                            } else {
                                window.open_path(Path::new(path));
                            }
                        }
                    }
                    "file.save" => window.save_current(false, false),
                    "file.save-as" => window.save_current(true, false),
                    "file.save-all" => window.save_all(),
                    "file.save-as-admin" => window.save_as_admin(),
                    "file.open-as-admin" => window.open_as_admin(),
                    "file.reload" => window.reload_current(),
                    "file.keep-mine" => window.keep_mine(),
                    "file.dismiss-notice" => window.dismiss_notice(),
                    "file.line-ending" => {
                        if let Some(ArgValue::Text(ending)) = invocation.get("ending") {
                            window.set_line_ending(ending);
                        }
                    }
                    "file.reopen-encoding" => {
                        if let Some(ArgValue::Text(encoding)) = invocation.get("encoding") {
                            window.reopen_encoding(encoding);
                        }
                    }
                    "tab.close-discard" => window.close_active_discard(),
                    "tab.save-and-close" => window.save_active_and_close(),
                    "edit.find" => window.open_find(false),
                    "edit.replace" => window.open_find(true),
                    "edit.find-next" => window.find_next(true),
                    "edit.find-previous" => window.find_next(false),
                    "edit.find-select-all" => window.find_select_all(),
                    "edit.replace-one" => window.replace_one(),
                    "edit.replace-all" => {
                        let replaced = window.replace_all();
                        window.replaced_toast(replaced);
                    }
                    "edit.find-regex" | "edit.find-case" | "edit.find-word" => {
                        window.toggle_search_pref(invocation.name())
                    }
                    "spell.toggle" => self.toggle_spelling(&window),
                    "spell.language" => {
                        if let Some(ArgValue::Text(language)) = invocation.get("language") {
                            self.set_spelling_language(&window, language);
                        }
                    }
                    _ => {}
                }
            }
            "view.problems"
            | "view.outline"
            | "outline.jump"
            | "lsp.next-diagnostic"
            | "lsp.previous-diagnostic"
            | "lsp.restart"
            | "lsp.stop"
            | "lsp.show-log" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "view.problems" => window.show_problems(),
                    "view.outline" => window.show_outline(),
                    "outline.jump" => {
                        if let Some(ArgValue::Number(row)) = invocation.get("row") {
                            window.activate_outline_row(*row as u32);
                        }
                    }
                    "lsp.next-diagnostic" => window.next_diagnostic(true),
                    "lsp.previous-diagnostic" => window.next_diagnostic(false),
                    "lsp.restart" => window.restart_lsp(),
                    "lsp.stop" => window.stop_lsp(),
                    "lsp.show-log" => window.show_lsp_log(),
                    _ => {}
                }
            }
            "lsp.restart-language" | "lsp.stop-language" => {
                let Some(ArgValue::Text(language)) = invocation.get("language") else {
                    crate::log!("command", "{caller}: {} has no language", invocation.name());
                    return;
                };
                if invocation.name() == "lsp.restart-language" {
                    self.restart_lsp_language(language);
                } else {
                    self.stop_lsp_language(language);
                }
            }
            "lsp.set-enabled" => {
                let (Some(ArgValue::Text(language)), Some(ArgValue::Bool(enabled))) =
                    (invocation.get("language"), invocation.get("enabled"))
                else {
                    crate::log!(
                        "command",
                        "{caller}: lsp.set-enabled is missing an argument"
                    );
                    return;
                };
                self.set_lsp_enabled(language, *enabled);
            }
            "markdown.preview" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                window.toggle_markdown_preview();
            }
            "markdown.render" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                window.toggle_markdown_rendered();
            }
            "tab.new" | "tab.close" | "tab.next" | "tab.previous" | "tab.move"
            | "view.goto-line" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "tab.new" => window.new_tab(),
                    "tab.close" => window.close_focused_tile(),
                    "tab.next" => window.next_tab(true),
                    "tab.previous" => window.next_tab(false),
                    "tab.move" => {
                        let from = number_argument(&invocation, "from");
                        let to = number_argument(&invocation, "to");
                        if let (Some(from), Some(to)) = (from, to) {
                            window.move_tab(from, to);
                        }
                    }
                    "view.goto-line" => window.open_goto_line(),
                    _ => {}
                }
            }
            "tab.open-in-own-tab"
            | "group.split"
            | "group.add-tab"
            | "group.close"
            | "group.rename"
            | "split.add-column"
            | "split.show-in-new-tile"
            | "split.move-tile-left"
            | "split.move-tile-right"
            | "split.move-tile-up"
            | "split.move-tile-down"
            | "split.focus-left"
            | "split.focus-right"
            | "split.focus-up"
            | "split.focus-down"
            | "split.focus-previous"
            | "split.focus-next" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "tab.open-in-own-tab" => window.open_in_own_tab(),
                    "group.split" => window.group_split(),
                    "group.add-tab" => {
                        if let Some(index) = number_argument(&invocation, "index") {
                            window.group_add_tab(index);
                        }
                    }
                    "group.close" => window.group_close(),
                    "group.rename" => {
                        if let Some(name) = text_argument(&invocation, "name") {
                            window.group_rename(name);
                        }
                    }
                    "split.add-column" => window.add_column(),
                    "split.show-in-new-tile" => window.show_in_new_tile(),
                    "split.move-tile-left" => window.move_tile(FocusDir::Left),
                    "split.move-tile-right" => window.move_tile(FocusDir::Right),
                    "split.move-tile-up" => window.move_tile(FocusDir::Up),
                    "split.move-tile-down" => window.move_tile(FocusDir::Down),
                    "split.focus-left" => window.focus_tile(FocusDir::Left),
                    "split.focus-right" => window.focus_tile(FocusDir::Right),
                    "split.focus-up" => window.focus_tile(FocusDir::Up),
                    "split.focus-down" => window.focus_tile(FocusDir::Down),
                    "split.focus-previous" => window.focus_reading(false),
                    "split.focus-next" => window.focus_reading(true),
                    _ => {}
                }
            }
            "search.quick-open"
            | "search.find-in-files"
            | "search.clear-references"
            | "search.next-result"
            | "search.previous-result"
            | "search.replace-in-files"
            | "search.toggle-replace"
            | "search.replace-all"
            | "search.replace-match"
            | "search.replace-in-file" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "search.quick-open" => window.quick_open(),
                    "search.find-in-files" => window.find_in_files(),
                    "search.clear-references" => window.clear_references(),
                    "search.next-result" => window.search_step(true),
                    "search.previous-result" => window.search_step(false),
                    "search.replace-in-files" => window.replace_in_files(),
                    "search.toggle-replace" => window.toggle_replace(),
                    "search.replace-all" => window.replace_all_in_files(),
                    "search.replace-match" => {
                        let Some(path) = text_argument(&invocation, "path") else {
                            crate::log!("command", "{caller}: replace-match has no path");
                            return;
                        };
                        let (Some(line), Some(start), Some(end)) = (
                            number_argument(&invocation, "line"),
                            number_argument(&invocation, "start"),
                            number_argument(&invocation, "end"),
                        ) else {
                            crate::log!("command", "{caller}: replace-match has no range");
                            return;
                        };
                        window.replace_match(
                            Path::new(path),
                            line as u32,
                            start as u32,
                            end as u32,
                        );
                    }
                    "search.replace-in-file" => {
                        if let Some(path) = text_argument(&invocation, "path") {
                            window.replace_in_file(Path::new(path));
                        }
                    }
                    _ => {}
                }
            }
            other => crate::log!("command", "{caller}: {other} has no handler"),
        }
    }
}

fn number_argument(invocation: &Invocation, name: &str) -> Option<usize> {
    match invocation.get(name) {
        Some(ArgValue::Number(value)) if *value >= 0 => Some(*value as usize),
        _ => None,
    }
}

/// Clamp to the config's opacity range and round to the slider's 5 % step,
/// without the floating-point dust that a repeated add would leave.
fn round_opacity(value: f64) -> f64 {
    let opacity = ((value.clamp(MIN_OPACITY, MAX_OPACITY) * 20.0).round() / 20.0)
        .clamp(MIN_OPACITY, MAX_OPACITY);
    (opacity * 100.0).round() / 100.0
}

/// What a settled opacity request changes. The saved value and the shown one
/// are kept apart because a slider drag previews through `Look` long before
/// the debounced `view.set-opacity` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpacityChange {
    show: bool,
    save: bool,
}

fn opacity_change(requested: f64, saved: f64, shown: f64) -> OpacityChange {
    OpacityChange {
        show: (requested - shown).abs() >= f64::EPSILON,
        save: (requested - saved).abs() >= f64::EPSILON,
    }
}

fn text_argument<'a>(invocation: &'a Invocation, name: &str) -> Option<&'a str> {
    match invocation.get(name) {
        Some(ArgValue::Text(value)) => Some(value),
        _ => None,
    }
}

fn action_name(command: &str) -> String {
    command.replace('.', "-")
}

/// Whether Vim mode owns this accelerator, so the app must leave it alone.
fn vim_takes(accelerator: &str) -> bool {
    VIM_TAKEN_ACCELERATORS.contains(&accelerator.to_ascii_lowercase().as_str())
}

/// Remove the first entry that matches. Returns whether one was removed; a
/// second close of the same window is a no-op.
fn forget_where<T>(items: &mut Vec<T>, matches: impl Fn(&T) -> bool) -> bool {
    match items.iter().position(matches) {
        Some(index) => {
            items.remove(index);
            true
        }
        None => false,
    }
}

/// Finish one `--wait`: set its exit status, then `done()`. For a remote
/// invocation `done()` terminates the launching process; for a local first
/// launch it does nothing, so dropping the waiter's application hold is what
/// lets the process leave its main loop once the last window is gone.
fn finish_waiter(waiter: Rc<Waiter>) {
    waiter.command_line.set_exit_code(glib::ExitCode::SUCCESS);
    waiter.command_line.done();
    crate::log!("wait", "waited tabs are closed");
}

#[cfg(test)]
mod tests {
    use super::OpacityChange;
    use super::forget_where;
    use super::opacity_change;
    use super::round_opacity;
    use super::vim_takes;

    #[test]
    fn opacity_is_clamped_and_rounded_to_five_percent() {
        assert_eq!(round_opacity(0.63), 0.65);
        assert_eq!(round_opacity(0.62), 0.60);
        assert_eq!(round_opacity(0.0), 0.50);
        assert_eq!(round_opacity(2.0), 1.00);
        assert_eq!(round_opacity(0.85), 0.85);
        assert_eq!(round_opacity(0.5 + 0.05 + 0.05), 0.60);
    }

    /// The M2u-r1 bug: `preview_opacity` had already put 1.0 into the look, so
    /// `set_opacity(1.0)` saw no difference and returned before writing. The
    /// save decision must compare with the config's saved value instead.
    #[test]
    fn a_previewed_opacity_is_saved_when_the_slider_settles() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-opacity-preview-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        gt_core::config::write_opacity(&path, 0.85).unwrap();

        // A slider drag: `preview_opacity(1.0)` moves the look and the
        // windows; the config stays at 0.85.
        let saved = 0.85;
        let commit = round_opacity(1.0);
        let shown = commit;
        assert_eq!(shown, 1.0);

        // The debounced command: the look already matches, the config does not.
        let settled = opacity_change(commit, saved, shown);
        assert_eq!(
            settled,
            OpacityChange {
                show: false,
                save: true
            }
        );
        if settled.save {
            gt_core::config::write_opacity(&path, commit).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("opacity = 1.0"), "{text}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Moving the slider back to the saved value must restore the windows
    /// without rewriting the config.
    #[test]
    fn returning_the_slider_to_the_saved_opacity_skips_the_write() {
        assert_eq!(
            opacity_change(0.85, 0.85, 1.0),
            OpacityChange {
                show: true,
                save: false
            }
        );
        assert_eq!(
            opacity_change(0.85, 0.85, 0.85),
            OpacityChange {
                show: false,
                save: false
            }
        );
    }

    #[test]
    fn vim_mode_takes_the_five_named_keys_and_no_others() {
        for accelerator in [
            "<Control>w",
            "<Control>i",
            "<Control>h",
            "<Control>g",
            "<Control><Shift>g",
            "<Control><Shift>G",
        ] {
            assert!(vim_takes(accelerator), "{accelerator}");
        }
        for accelerator in [
            "<Control>s",
            "<Control>Page_Down",
            "<Control>f",
            "<Control>q",
        ] {
            assert!(!vim_takes(accelerator), "{accelerator}");
        }
    }

    #[test]
    fn forgetting_a_window_removes_only_that_one() {
        let mut windows = vec![1_u32, 2, 3];
        assert!(forget_where(&mut windows, |open| *open == 2));
        assert_eq!(windows, [1, 3]);
    }

    #[test]
    fn forgetting_a_window_twice_is_a_no_op() {
        let mut windows = vec![1_u32, 2];
        assert!(forget_where(&mut windows, |open| *open == 1));
        assert!(!forget_where(&mut windows, |open| *open == 1));
        assert_eq!(windows, [2]);
    }

    #[test]
    fn forgetting_the_last_window_leaves_an_empty_list() {
        let mut windows = vec![7_u32];
        assert!(forget_where(&mut windows, |open| *open == 7));
        assert!(windows.is_empty());
    }
}
