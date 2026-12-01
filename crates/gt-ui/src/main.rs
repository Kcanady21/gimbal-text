// SPDX-License-Identifier: GPL-3.0-or-later
//! Gimbal Text: the GTK4 + libadwaita front end.

mod app;
mod find;
mod header;
mod log;
mod look;
mod platform;
mod root;
mod spell;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

thread_local! {
    /// The process state, alive for as long as the app runs.
    static STATE: RefCell<Option<Rc<app::State>>> = const { RefCell::new(None) };
}

fn main() -> gtk::glib::ExitCode {
    log::start();
    log::install_panic_hook();
    log::install_glib_writer();

    let application = adw::Application::builder()
        .application_id(gt_core::APP_ID)
        .build();
    application.connect_startup(|_| log::init_primary());
    application.connect_activate(activate);
    application.connect_shutdown(|_| log::shutdown());
    application.run()
}

fn activate(application: &adw::Application) {
    let state = STATE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(state) = slot.as_ref() {
            return state.clone();
        }
        let state = app::State::new(application);
        *slot = Some(state.clone());
        state
    });
    let window = window::EditorWindow::new(&state, application);
    state.register_window(&window);
    window.present();
}
