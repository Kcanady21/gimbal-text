// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/header.rs
//! The window's custom header: ☰, the tab strip and the desktop's window
//! buttons.
//!
//! M1a draws one static pill. M1b makes the strip real (new/close/switch,
//! drag to reorder, overflow); the window buttons and their platform rules
//! are complete here.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::gdk;
use gtk::prelude::*;

use crate::log;
use crate::look::icons::{self, MockupIcon};
use crate::look::tokens::{GAP_S, scaled};
use crate::platform;
use crate::window::EditorWindow;
use gt_core::command::Invocation;

pub struct Header {
    handle: gtk::WindowHandle,
    menu_button: gtk::Button,
    strip: gtk::Fixed,
    win_left: gtk::Box,
    win_right: gtk::Box,
    /// The Maximize buttons' images, so a maximize toggle swaps their glyph
    /// without rebuilding (and destroying the clicked button).
    win_maximize: RefCell<Vec<(gtk::Button, gtk::Image)>>,
    ui: RefCell<Weak<EditorWindow>>,
    wired: Cell<bool>,
}

impl Header {
    pub fn new() -> Rc<Self> {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.set_hexpand(true);

        let win_left = gtk::Box::new(gtk::Orientation::Horizontal, 0);

        let menu_button = icon_button("open-menu-symbolic", "nav");
        menu_button.set_tooltip_text(Some("Menu"));
        menu_button.update_property(&[gtk::accessible::Property::Label("Menu")]);
        row.append(&menu_button);

        let strip = gtk::Fixed::new();
        strip.add_css_class("gl-strip");
        strip.set_valign(gtk::Align::Center);
        row.append(&strip);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.add_css_class("gl-header-spacer");
        spacer.set_hexpand(true);
        row.append(&spacer);

        // A zero-minimum External scroller lets the header shrink while the
        // strip re-flows; the window buttons stay outside it, so a narrow
        // window can never scroll them out of sight (Kyle, Nov 29).
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        scroller.set_min_content_width(0);
        scroller.set_propagate_natural_width(false);
        scroller.set_has_frame(false);
        scroller.set_child(Some(&row));
        scroller.set_hexpand(true);

        let win_right = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        outer.add_css_class("gl-header");
        outer.append(&win_left);
        outer.append(&scroller);
        outer.append(&win_right);
        let handle = gtk::WindowHandle::builder().child(&outer).build();

        Rc::new(Self {
            handle,
            menu_button,
            strip,
            win_left,
            win_right,
            win_maximize: RefCell::new(Vec::new()),
            ui: RefCell::new(Weak::new()),
            wired: Cell::new(false),
        })
    }

    /// The header's widget, for the window's box.
    pub fn widget(&self) -> &gtk::WindowHandle {
        &self.handle
    }

    fn window_ui(&self) -> Option<Rc<EditorWindow>> {
        self.ui.borrow().upgrade()
    }

    /// Attach the window: the ☰ handler, the one pill and the window buttons.
    /// Called once, after the window exists.
    pub fn wire(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        if self.wired.replace(true) {
            return;
        }
        *self.ui.borrow_mut() = Rc::downgrade(ui);

        let header = self.clone();
        self.menu_button
            .connect_clicked(move |_| header.open_menu());

        self.build_pill();
        self.rebuild_window_buttons(ui);
        self.watch(ui);
    }

    /// M1a's one tab. Its ✕ closes the window; M1b gives it tab behaviour.
    fn build_pill(self: &Rc<Self>) {
        let pill = gtk::CenterBox::new();
        pill.add_css_class("gl-pill");
        pill.add_css_class("tab");
        pill.add_css_class("active");
        pill.set_valign(gtk::Align::Center);
        let name = gtk::Label::builder()
            .label("Untitled")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(48)
            .build();
        pill.set_center_widget(Some(&name));

        let close = gtk::Button::new();
        close.add_css_class("gl-pill-close");
        close.set_valign(gtk::Align::Center);
        close.set_tooltip_text(Some("Close"));
        close.update_property(&[gtk::accessible::Property::Label("Close")]);
        close.set_child(Some(&gtk::Image::from_icon_name("window-close-symbolic")));
        let header = self.clone();
        close.connect_clicked(move |_| {
            if let Some(ui) = header.window_ui() {
                ui.gtk_window().close();
            }
        });
        pill.set_end_widget(Some(&close));

        // The pill sits at the strip's left edge; the Fixed gives M1b the
        // per-pill coordinates its slide animation will use.
        self.strip.put(&pill, 0.0, 0.0);
    }

    fn open_menu(self: &Rc<Self>) {
        let Some(ui) = self.window_ui() else {
            return;
        };
        let popover = gtk::Popover::new();
        popover.set_parent(&self.menu_button);
        popover.set_has_arrow(false);
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.add_css_class("gl-menu");

        menu.append(&heading("Gimbal Text"));
        menu.append(&self.menu_item(&ui, "New Window", "window.new", &popover));
        menu.append(&heading("View"));
        menu.append(&self.menu_item(&ui, "Scale Up", "view.scale-up", &popover));
        menu.append(&self.menu_item(&ui, "Scale Down", "view.scale-down", &popover));
        menu.append(&self.menu_item(&ui, "Reset Scale", "view.scale-reset", &popover));
        menu.append(&note(&format!("Scale {:.0} %", ui.state().scale() * 100.0)));
        menu.append(&rule());
        menu.append(&self.menu_item(&ui, "Quit", "app.quit", &popover));

        popover.set_child(Some(&menu));
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
    }

    fn menu_item(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        command: &str,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.append(&gtk::Label::new(Some(label)));
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);
        if let Some(accelerator) = ui.state().config.shortcut(command) {
            let hint = gtk::Label::new(Some(&accelerator_label(accelerator)));
            hint.add_css_class("gl-menu-accelerator");
            row.append(&hint);
        }
        let button = gtk::Button::new();
        button.add_css_class("gl-menu-item");
        button.set_child(Some(&row));
        button.set_hexpand(true);
        let invocation = Invocation::new(command);
        let state = ui.state().clone();
        let popover = popover.clone();
        button.connect_clicked(move |_| {
            popover.popdown();
            state.dispatch(gt_core::command::Caller::Ui, invocation.clone());
        });
        button
    }

    /// Rebuild both window-button groups from the desktop's layout, the
    /// compositor's capabilities and the window's own state.
    fn rebuild_window_buttons(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        let window = ui.gtk_window().clone();
        let layout = gtk::Settings::default()
            .and_then(|settings| settings.gtk_decoration_layout())
            .map(|layout| layout.to_string());
        // `None` until GDK has a surface with a configure, and an empty set
        // means the compositor said nothing: both trust the layout.
        let caps = window
            .surface()
            .and_then(|surface| surface.downcast::<gdk::Toplevel>().ok())
            .map(|toplevel| toplevel.capabilities())
            .filter(|caps| !caps.is_empty());
        let (left, right) = platform::window_buttons(
            layout.as_deref(),
            caps,
            window.is_resizable(),
            window.is_deletable(),
            platform::controls_here().float == platform::FloatAction::NiriToggle,
        );
        self.clear_window_buttons();
        let maximized = window.is_maximized();
        for (group, buttons, left) in [
            (&self.win_left, left, true),
            (&self.win_right, right, false),
        ] {
            for button in buttons {
                let widget = self.make_window_button(window.upcast_ref(), button, maximized);
                if left {
                    widget.add_css_class("left");
                }
                group.append(&widget);
            }
        }
        log::write_line(
            "header",
            format_args!(
                "window buttons: {} left, {} right (layout {layout:?}, caps {caps:?})",
                self.win_left.observe_children().n_items(),
                self.win_right.observe_children().n_items()
            ),
            true,
        );
    }

    fn clear_window_buttons(&self) {
        for group in [&self.win_left, &self.win_right] {
            while let Some(child) = group.first_child() {
                group.remove(&child);
            }
        }
        self.win_maximize.borrow_mut().clear();
    }

    fn make_window_button(
        self: &Rc<Self>,
        window: &gtk::Window,
        kind: platform::WindowButton,
        maximized: bool,
    ) -> gtk::Button {
        match kind {
            platform::WindowButton::Minimize => {
                let window = window.clone();
                let button = icon_button("window-minimize-symbolic", "winbtn");
                button.set_tooltip_text(Some("Minimize"));
                button.update_property(&[gtk::accessible::Property::Label("Minimize")]);
                button.connect_clicked(move |_| window.minimize());
                button
            }
            platform::WindowButton::Maximize => {
                let (button, image) = self.maximize_button(maximized);
                let window = window.clone();
                button.connect_clicked(move |_| {
                    platform::toggle_float(&window, platform::FloatAction::Maximize);
                });
                self.win_maximize.borrow_mut().push((button.clone(), image));
                button
            }
            platform::WindowButton::Float => {
                let window = window.clone();
                let button = icons::button(MockupIcon::Float);
                button.add_css_class("winbtn");
                button.add_css_class("float");
                button.set_valign(gtk::Align::Center);
                button.set_tooltip_text(Some("Toggle Floating"));
                button.update_property(&[gtk::accessible::Property::Label("Toggle Floating")]);
                button.connect_clicked(move |_| {
                    platform::toggle_float(&window, platform::controls_here().float);
                });
                button
            }
            platform::WindowButton::Close => {
                let window = window.clone();
                let button = icons::button(MockupIcon::Close);
                button.add_css_class("winbtn");
                button.add_css_class("close");
                button.set_valign(gtk::Align::Center);
                button.set_tooltip_text(Some("Close"));
                button.update_property(&[gtk::accessible::Property::Label("Close")]);
                button.connect_clicked(move |_| window.close());
                button
            }
        }
    }

    /// The Maximize button's two states. The Float glyph is the familiar
    /// two-window restore mark; the Maximize glyph is one window.
    fn maximize_button(&self, maximized: bool) -> (gtk::Button, gtk::Image) {
        let (icon, class, label) = maximize_face(maximized);
        let button = icons::button(icon);
        button.add_css_class("winbtn");
        button.add_css_class(class);
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        let image = button
            .child()
            .and_then(|child| child.downcast::<gtk::Image>().ok())
            .expect("an icon button's child is its image");
        (button, image)
    }

    /// Swap Maximize/Restore in place: a rebuild from inside the clicked
    /// button's own handler would destroy it mid-signal.
    fn sync_maximize_glyph(&self, maximized: bool) {
        let (icon, class, label) = maximize_face(maximized);
        for (button, image) in self.win_maximize.borrow().iter() {
            image.set_paintable(Some(&icons::svg(icon)));
            button.remove_css_class("float");
            button.remove_css_class("maximize");
            button.add_css_class(class);
            button.set_tooltip_text(Some(label));
            button.update_property(&[gtk::accessible::Property::Label(label)]);
        }
    }

    /// The button glyphs depend on capabilities, which arrive with the
    /// surface's first configure, and on the desktop's layout, which can
    /// change live.
    fn watch(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        let window = ui.gtk_window().clone();
        let header = Rc::downgrade(self);
        let weak_ui = Rc::downgrade(ui);
        window.connect_realize(move |window| {
            let header = header.upgrade();
            let ui = weak_ui.upgrade();
            let (Some(header), Some(ui)) = (header, ui) else {
                return;
            };
            if let Some(toplevel) = window
                .surface()
                .and_then(|surface| surface.downcast::<gdk::Toplevel>().ok())
            {
                let header = Rc::downgrade(&header);
                let weak_ui = Rc::downgrade(&ui);
                toplevel.connect_capabilities_notify(move |_| {
                    if let (Some(header), Some(ui)) = (header.upgrade(), weak_ui.upgrade()) {
                        header.rebuild_window_buttons(&ui);
                    }
                });
            }
            header.rebuild_window_buttons(&ui);
        });

        if let Some(settings) = gtk::Settings::default() {
            let header = Rc::downgrade(self);
            let weak_ui = Rc::downgrade(ui);
            settings.connect_gtk_decoration_layout_notify(move |_| {
                if let (Some(header), Some(ui)) = (header.upgrade(), weak_ui.upgrade()) {
                    header.rebuild_window_buttons(&ui);
                }
            });
        }

        let header = Rc::downgrade(self);
        window.connect_maximized_notify(move |window| {
            if let Some(header) = header.upgrade() {
                header.sync_maximize_glyph(window.is_maximized());
            }
        });
    }
}

fn maximize_face(maximized: bool) -> (MockupIcon, &'static str, &'static str) {
    if maximized {
        (MockupIcon::Float, "float", "Restore")
    } else {
        (MockupIcon::Maximize, "maximize", "Maximize")
    }
}

fn icon_button(icon_name: &str, extra: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("gl-icon-button");
    if !extra.is_empty() {
        button.add_css_class(extra);
    }
    button.set_child(Some(&gtk::Image::from_icon_name(icon_name)));
    button
}

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("gl-menu-item");
    label.set_xalign(0.0);
    label
}

fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("gl-menu-note");
    label.set_xalign(0.0);
    label
}

fn rule() -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
    line.add_css_class("gl-rule");
    line.set_margin_top(scaled(GAP_S, 1.0));
    line.set_margin_bottom(scaled(GAP_S, 1.0));
    line
}

/// `app.quit` → `Ctrl+Q` for the menu's right-hand column.
pub fn accelerator_label(accelerator: &str) -> String {
    let mut text = accelerator.to_string();
    for (from, to) in [
        ("<Control>", "Ctrl+"),
        ("<Shift>", "Shift+"),
        ("<Alt>", "Alt+"),
        ("<Super>", "Super+"),
    ] {
        text = text.replace(from, to);
    }
    text.split('+')
        .map(|part| match part {
            "plus" => "+".to_string(),
            "minus" => "−".to_string(),
            _ => match part.chars().next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + &part[first.len_utf8()..],
            },
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::tokens::ICON_HEADER_SMALL;

    #[test]
    fn accelerators_read_like_gnome() {
        assert_eq!(accelerator_label("<Control>q"), "Ctrl+Q");
        assert_eq!(accelerator_label("<Control>plus"), "Ctrl++");
        assert_eq!(accelerator_label("<Control>minus"), "Ctrl+−");
        assert_eq!(accelerator_label("<Control><Shift>s"), "Ctrl+Shift+S");
        assert_eq!(accelerator_label("<Alt>F4"), "Alt+F4");
    }

    #[test]
    fn the_motion_setting_is_the_shared_one() {
        assert_eq!(crate::look::motion::ms(200), 300);
        assert_eq!(ICON_HEADER_SMALL, 24.0);
    }
}
