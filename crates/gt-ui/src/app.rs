// SPDX-License-Identifier: GPL-3.0-or-later
//! The process state: config, the one look, the open windows and the
//! dispatcher every menu and shortcut goes through.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;

use crate::look::Look;
use crate::window::EditorWindow;
use gt_core::command::{self, ArgValue, Caller, Invocation};
use gt_core::config::{self, Config, MAX_EDITOR_ZOOM, MAX_SCALE, MIN_EDITOR_ZOOM, MIN_SCALE};
use gt_core::paths;

/// One step of `view.scale-up`/`down`, in the same hundredths the config
/// stores.
pub const SCALE_STEP: f64 = 0.05;
/// One step of `view.text-zoom-*`.
pub const EDITOR_ZOOM_STEP: f64 = 0.10;

pub struct State {
    application: adw::Application,
    config: RefCell<Config>,
    config_path: Option<PathBuf>,
    pub look: Rc<Look>,
    scale: Cell<f64>,
    windows: RefCell<Vec<Rc<EditorWindow>>>,
    /// Unsaved buffers found at start. The first window takes them.
    recovered: RefCell<Vec<gt_core::recovery::Recovered>>,
}

impl State {
    pub fn new(application: &adw::Application) -> Rc<Self> {
        let config_path = config::default_path();
        let loaded = config::load(config_path.as_deref());
        for warning in &loaded.warnings {
            crate::log!("config", "{warning}");
        }
        let config = loaded.config;
        if config_path.is_none() {
            crate::log!("config", "no config path; using defaults");
        }
        let look = Look::new(
            config.scale,
            config.opacity,
            config.font.clone(),
            config.editor_font.clone(),
            config.editor_zoom,
            config.color_scheme.clone(),
        );
        let recovered = gt_core::recovery::Store::default_store()
            .map(|store| store.scan())
            .unwrap_or_default();
        if !recovered.is_empty() {
            crate::log!(
                "recovery",
                "found {} unsaved buffer(s) to restore",
                recovered.len()
            );
        }
        let state = Rc::new(Self {
            application: application.clone(),
            scale: Cell::new(config.scale),
            config: RefCell::new(config),
            config_path,
            look,
            windows: RefCell::new(Vec::new()),
            recovered: RefCell::new(recovered),
        });
        state.install_actions();
        let weak = Rc::downgrade(&state);
        state.look.set_on_scheme_change(move || {
            if let Some(state) = weak.upgrade() {
                state.apply_style_scheme();
            }
        });
        let config = state.config.borrow();
        crate::log!(
            "config",
            "scale {:.2}, opacity {:.2}, editor zoom {:.2}, font {:?}, editor font {:?}, scheme {:?}, {} shortcut(s)",
            config.scale,
            config.opacity,
            config.editor_zoom,
            config.font,
            config.editor_font,
            config.color_scheme,
            config.shortcuts.len()
        );
        drop(config);
        state
    }

    pub fn config(&self) -> std::cell::Ref<'_, Config> {
        self.config.borrow()
    }

    /// Take the recovered buffers for the first window; later windows start
    /// with an untitled tab.
    pub fn take_recovery(&self) -> Vec<gt_core::recovery::Recovered> {
        std::mem::take(&mut *self.recovered.borrow_mut())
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
            let accelerators = self.config.borrow().accelerators(command.name);
            if !accelerators.is_empty() {
                let refs: Vec<&str> = accelerators.iter().map(String::as_str).collect();
                self.application
                    .set_accels_for_action(&format!("app.{action_name}"), &refs);
                crate::log!("shortcut", "{} is {}", command.name, refs.join(", "));
            }
        }
    }

    pub fn scale(&self) -> f64 {
        self.scale.get()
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

    pub fn set_editor_zoom(&self, zoom: f64) {
        let zoom = (zoom.clamp(MIN_EDITOR_ZOOM, MAX_EDITOR_ZOOM) * 100.0).round() / 100.0;
        if (zoom - self.look.editor_zoom()).abs() < f64::EPSILON {
            return;
        }
        self.config.borrow_mut().editor_zoom = zoom;
        self.look.set_editor_zoom(zoom);
        crate::log!("zoom", "editor text {zoom:.2}");
        self.with_path(|path| config::write_editor_zoom(path, zoom));
    }

    pub fn register_window(&self, window: &Rc<EditorWindow>) {
        self.windows.borrow_mut().push(window.clone());
    }

    /// The window's `destroy` handler calls this once the close is certain.
    pub fn unregister_window(&self, window: &adw::ApplicationWindow) {
        let removed = {
            let mut windows = self.windows.borrow_mut();
            forget_where(&mut windows, |open| open.gtk_window() == window)
        };
        if removed {
            let open = self.windows.borrow().len();
            crate::log!("window", "closed ({open} open)");
        }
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

    fn window_list(&self) -> Vec<Rc<EditorWindow>> {
        // Closed windows unregister from their `destroy` handler, so every
        // entry here is still open.
        self.windows.borrow().clone()
    }

    fn active_window(&self) -> Option<Rc<EditorWindow>> {
        let windows = self.window_list();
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
        crate::log!("vim", "mode {}", if on { "on" } else { "off" });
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
        match invocation.name() {
            "app.quit" => {
                crate::log!("command", "{caller} quits");
                self.application.quit();
            }
            "window.new" => {
                let window = EditorWindow::new(self, &self.application);
                self.register_window(&window);
                window.present();
            }
            "view.scale-up" => self.set_scale(self.scale.get() + SCALE_STEP),
            "view.scale-down" => self.set_scale(self.scale.get() - SCALE_STEP),
            "view.scale-reset" => self.set_scale(1.0),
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
            "tab.new" | "tab.close" | "tab.next" | "tab.previous" | "tab.move"
            | "view.goto-line" => {
                let Some(window) = self.active_window() else {
                    crate::log!("command", "{caller}: no active window");
                    return;
                };
                match invocation.name() {
                    "tab.new" => window.new_tab(),
                    "tab.close" => window.close_tab(window.active_index()),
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

fn action_name(command: &str) -> String {
    command.replace('.', "-")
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

#[cfg(test)]
mod tests {
    use super::forget_where;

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
