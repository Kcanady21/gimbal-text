// SPDX-License-Identifier: GPL-3.0-or-later
//! One editor window: the custom header over an empty body (M1a).
//!
//! The body becomes the tab's editor in M1b; the window, its look, its blur
//! and its window buttons are complete here.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

use crate::app::State;
use crate::header::Header;
use crate::look::blur::Blur;
use crate::look::tokens::{DEFAULT_H, DEFAULT_W, scaled};

pub struct EditorWindow {
    window: adw::ApplicationWindow,
    state: Rc<State>,
    /// The header must outlive the widgets it built; M1b reaches the tab
    /// strip through it.
    _header: Rc<Header>,
    blur: RefCell<Blur>,
}

impl EditorWindow {
    pub fn new(state: &Rc<State>, application: &adw::Application) -> Rc<Self> {
        let scale = state.scale();
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title(gt_core::APP_NAME)
            .build();
        window.set_default_size(
            scaled(f64::from(DEFAULT_W), scale),
            scaled(f64::from(DEFAULT_H), scale),
        );
        window.add_css_class("gimbal-look");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.set_content(Some(&root));

        let header = Header::new();
        root.append(header.widget());

        // Empty in M1a; M1b puts the source view here.
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("gl-body");
        body.set_vexpand(true);
        root.append(&body);

        let blur = Blur::attach(
            window.upcast_ref::<gtk::Window>(),
            scale,
            state.look.opacity(),
        );

        let ui = Rc::new(Self {
            window,
            state: state.clone(),
            _header: header.clone(),
            blur: RefCell::new(blur),
        });
        header.wire(&ui);
        crate::log!("window", "opened a window at scale {scale:.2}");
        ui
    }

    pub fn gtk_window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn state(&self) -> &Rc<State> {
        &self.state
    }

    pub fn present(&self) {
        self.window.present();
    }

    /// The scale changed: the stylesheet is regenerated once by `Look`; the
    /// blur's corner radius is the per-window part.
    pub fn set_scale(&self, scale: f64) {
        self.blur.borrow().set_scale(scale);
    }
}
