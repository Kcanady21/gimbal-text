// SPDX-License-Identifier: GPL-3.0-or-later
//! The process state: config, the one look, the open windows and the
//! dispatcher every menu and shortcut goes through.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::gio;

use crate::look::Look;
use crate::window::EditorWindow;
use gt_core::command::{self, Caller, Invocation};
use gt_core::config::{self, Config, MAX_SCALE, MIN_SCALE};

/// One step of `view.scale-up`/`down`, in the same hundredths the config
/// stores.
pub const SCALE_STEP: f64 = 0.05;

pub struct State {
    application: adw::Application,
    pub config: Config,
    config_path: Option<PathBuf>,
    pub look: Rc<Look>,
    scale: Cell<f64>,
    windows: RefCell<Vec<Weak<EditorWindow>>>,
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
        let look = Look::new(config.scale, config.opacity, config.font.clone());
        let state = Rc::new(Self {
            application: application.clone(),
            scale: Cell::new(config.scale),
            config,
            config_path,
            look,
            windows: RefCell::new(Vec::new()),
        });
        state.install_actions();
        crate::log!(
            "config",
            "scale {:.2}, opacity {:.2}, font {:?}, editor font {:?}, {} shortcut(s)",
            state.config.scale,
            state.config.opacity,
            state.config.font,
            state.config.editor_font,
            state.config.shortcuts.len()
        );
        state
    }

    /// Every action is a named command; these app actions only build the
    /// invocation, and the config's accelerator strings are installed here.
    fn install_actions(self: &Rc<Self>) {
        let actions = [
            ("quit", "app.quit"),
            ("new-window", "window.new"),
            ("scale-up", "view.scale-up"),
            ("scale-down", "view.scale-down"),
            ("scale-reset", "view.scale-reset"),
        ];
        for (action_name, command_name) in actions {
            let action = gio::SimpleAction::new(action_name, None);
            let state = self.clone();
            let invoked = command_name.to_string();
            action.connect_activate(move |_, _| {
                state.dispatch(Caller::Hotkey, Invocation::new(&invoked));
            });
            self.application.add_action(&action);
            if let Some(accelerator) = self.config.shortcut(command_name) {
                self.application
                    .set_accels_for_action(&format!("app.{action_name}"), &[accelerator]);
                crate::log!("shortcut", "{command_name} is {accelerator}");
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
        self.look.set_scale(scale);
        for window in self.windows.borrow().iter().filter_map(Weak::upgrade) {
            window.set_scale(scale);
        }
        crate::log!("scale", "{scale:.2}");
        if let Some(path) = &self.config_path
            && let Err(error) = config::write_scale(path, scale)
        {
            crate::log!("config", "cannot write {}: {error}", path.display());
        }
    }

    pub fn register_window(&self, window: &Rc<EditorWindow>) {
        self.windows.borrow_mut().push(Rc::downgrade(window));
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
            other => crate::log!("command", "{caller}: {other} has no handler"),
        }
    }
}
