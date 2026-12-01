// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/header.rs
//! The window's custom header: ☰, the tab strip, the new-tab button and the
//! desktop's window buttons.
//!
//! The strip is a `GtkFixed` like Gimbal Files': each pill sits at a pitch,
//! drag reorder uses the same layout arithmetic, and when the tabs no longer
//! fit the strip collapses to one "N tabs" pill with a popover list.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};

use gtk::gdk;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;

use crate::log;
use crate::look::css;
use crate::look::icons::{self, MockupIcon};
use crate::look::tokens::{GAP_L, GAP_S, HEADER_INSET, MENU_MAX_H, scaled};
use crate::platform;
use crate::spell;
use crate::window::{EditorWindow, GroupView, TabView};
use gt_core::command::{Caller, Invocation};
use gt_core::config::{FOLLOW_DESKTOP, READING_COLORS, READING_GRAY, READING_PAPER, READING_THEME};
use gt_core::format::LineEnding;

#[derive(Clone, Copy)]
struct DragState {
    index: usize,
    start_x: f64,
    start_y: f64,
    base: f64,
    to: usize,
}

/// The three size rows in the ☰ menu's View section. Each row changes one
/// setting and updates its own percentage without closing the menu.
#[derive(Clone, Copy)]
enum SizeKind {
    Scale,
    UiText,
    Editor,
}

impl SizeKind {
    fn label(self) -> &'static str {
        match self {
            SizeKind::Scale => "Interface Size",
            SizeKind::UiText => "Interface Text",
            SizeKind::Editor => "Editor Text",
        }
    }

    fn value(self, ui: &EditorWindow) -> f64 {
        match self {
            SizeKind::Scale => ui.state().scale(),
            SizeKind::UiText => ui.state().ui_text_size(),
            SizeKind::Editor => ui.state().look.editor_zoom(),
        }
    }

    fn smaller(self) -> &'static str {
        match self {
            SizeKind::Scale => "view.scale-down",
            SizeKind::UiText => "view.ui-text-smaller",
            SizeKind::Editor => "view.text-zoom-out",
        }
    }

    fn larger(self) -> &'static str {
        match self {
            SizeKind::Scale => "view.scale-up",
            SizeKind::UiText => "view.ui-text-larger",
            SizeKind::Editor => "view.text-zoom-in",
        }
    }

    fn reset(self) -> &'static str {
        match self {
            SizeKind::Scale => "view.scale-reset",
            SizeKind::UiText => "view.ui-text-reset",
            SizeKind::Editor => "view.text-zoom-reset",
        }
    }
}

/// `1.0` → `100 %`.
fn size_percent(value: f64) -> String {
    format!("{:.0} %", value * 100.0)
}

pub struct Header {
    handle: gtk::WindowHandle,
    menu_button: gtk::Button,
    new_tab: gtk::Button,
    strip: gtk::Fixed,
    scroller: gtk::ScrolledWindow,
    win_left: gtk::Box,
    win_right: gtk::Box,
    /// The Maximize buttons' images, so a maximize toggle swaps their glyph
    /// without rebuilding (and destroying the clicked button).
    win_maximize: RefCell<Vec<(gtk::Button, gtk::Image)>>,
    /// How many window buttons are drawn, both sides together.
    win_button_total: Cell<usize>,
    /// The pill widgets in strip order (each is a `gl-pill-wrap`).
    pills: RefCell<Vec<gtk::Widget>>,
    drag: Cell<Option<DragState>>,
    /// The scroller's page size: the visible width the strip has.
    available: Cell<i32>,
    scale: Cell<f64>,
    /// The interface text multiplier, kept for the pill widths and title
    /// budgets that do not have the window at hand.
    ui_text: Cell<f64>,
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

        let new_tab = icons::button(MockupIcon::NewTab);
        new_tab.add_css_class("newtab");
        new_tab.set_valign(gtk::Align::Center);
        new_tab.set_tooltip_text(Some("New Tab"));
        new_tab.update_property(&[gtk::accessible::Property::Label("New Tab")]);
        row.append(&new_tab);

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
            new_tab,
            strip,
            scroller,
            win_left,
            win_right,
            win_maximize: RefCell::new(Vec::new()),
            win_button_total: Cell::new(0),
            pills: RefCell::new(Vec::new()),
            drag: Cell::new(None),
            available: Cell::new(0),
            scale: Cell::new(1.0),
            ui_text: Cell::new(1.0),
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

    /// Attach the window: the ☰ and new-tab handlers, the window buttons and
    /// the tab-strip signals. Called once, after the window exists.
    pub fn wire(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        if self.wired.replace(true) {
            return;
        }
        *self.ui.borrow_mut() = Rc::downgrade(ui);

        let header = self.clone();
        self.menu_button
            .connect_clicked(move |_| header.open_menu());

        // Debug-only Broadway hook: `GIMBAL_TEXT_TEST_OPACITY=<percent>` opens
        // the menu so its Opacity row is built; the row then sets its own
        // scale, exactly as a drag does.
        #[cfg(debug_assertions)]
        if std::env::var_os("GIMBAL_TEXT_TEST_OPACITY").is_some() {
            let header = self.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                header.open_menu();
            });
        }

        let header = self.clone();
        self.new_tab.connect_clicked(move |_| {
            if let Some(ui) = header.window_ui() {
                ui.state().dispatch(Caller::Ui, Invocation::new("tab.new"));
            }
        });

        // The visible width drives `header_fits`. Never rebuild mid-drag.
        let weak = Rc::downgrade(self);
        self.scroller.hadjustment().connect_notify_local(
            Some("page-size"),
            move |adjustment, _| {
                let width = adjustment.page_size() as i32;
                let Some(header) = weak.upgrade() else {
                    return;
                };
                if width > 0 && width != header.available.get() {
                    header.available.set(width);
                    if header.drag.get().is_none()
                        && let Some(ui) = header.window_ui()
                    {
                        header.refresh(&ui);
                    }
                }
            },
        );

        self.rebuild_window_buttons(ui);
        self.watch(ui);
        self.refresh(ui);
    }

    /// Rebuild the strip from the window's pills, collapsing to the overflow
    /// pill when `header_fits` says the pills cannot fit.
    pub fn refresh(self: &Rc<Self>, ui: &Rc<EditorWindow>) {
        self.scale.set(ui.state().scale());
        self.ui_text.set(ui.state().ui_text_size());
        let views = ui.group_views();
        let collapsed = self.update_layout(ui, views.len(), ui.tab_count());

        // The old popover is unparented by its pill's destroy handler as the
        // strip is cleared.
        self.pills.borrow_mut().clear();
        while let Some(child) = self.strip.first_child() {
            self.strip.remove(&child);
        }

        if collapsed {
            let widget = self.make_accordion(ui, &views);
            self.strip.put(&widget, 0.0, 0.0);
            self.pills.borrow_mut().push(widget);
        } else {
            let pitch = self.pitch();
            for (index, view) in views.iter().enumerate() {
                let widget = self.make_pill(ui, index, view);
                self.strip.put(&widget, index as f64 * pitch, 0.0);
                self.pills.borrow_mut().push(widget);
            }
        }
        log::write_line(
            "header",
            format_args!(
                "{} pill(s), {} tab(s), {} pills, overflow {}",
                views.len(),
                ui.tab_count(),
                self.pills.borrow().len(),
                collapsed
            ),
            true,
        );
    }

    fn pitch(&self) -> f64 {
        (css::tab_pill_width(self.scale.get(), self.ui_text.get())
            + scaled(GAP_L, self.scale.get())) as f64
    }

    fn update_layout(&self, ui: &Rc<EditorWindow>, pills: usize, tab_count: usize) -> bool {
        let scale = ui.state().scale();
        let available = self.available.get();
        if available <= 0 || tab_count == 0 {
            return false;
        }
        // `available` is the scroller's width: the header minus its insets
        // and the pinned window buttons. `header_fits` budgets the whole
        // header, so add those back; the new-tab button lives inside the
        // scroller and is subtracted.
        let whole = available
            + 2 * scaled(HEADER_INSET, scale)
            + self.win_button_total.get() as i32 * css::window_button_width(scale);
        let fit = css::header_fits(
            whole - css::new_tab_width(scale),
            pills,
            self.win_button_total.get(),
            scale,
            ui.state().ui_text_size(),
        );
        !fit.fits && tab_count > 1
    }

    fn make_pill(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        index: usize,
        view: &GroupView,
    ) -> gtk::Widget {
        let pill = gtk::CenterBox::new();
        pill.add_css_class("gl-pill");
        pill.add_css_class("tab");
        pill.set_valign(gtk::Align::Center);
        if view.active {
            pill.add_css_class("active");
        }
        if view.selected {
            pill.add_css_class("selected");
        }
        let tooltip = if view.split {
            format!("{} ({} tiles)", view.title, view.tabs.len())
        } else {
            view.title.clone()
        };
        pill.set_tooltip_text(Some(&tooltip));
        pill.update_property(&[gtk::accessible::Property::Label(view.title.as_str())]);
        let chars = css::tab_title_chars(self.scale.get(), self.ui_text.get());
        pill.set_center_widget(Some(&tab_content(
            &TabView {
                title: view.title.clone(),
                active: view.active,
                modified: view.modified,
                admin: view.admin,
            },
            chars,
        )));

        let close = gtk::Button::new();
        close.add_css_class("gl-pill-close");
        close.set_valign(gtk::Align::Center);
        let close_label = if view.split {
            "Close Group"
        } else {
            "Close Tab"
        };
        close.set_tooltip_text(Some(close_label));
        close.update_property(&[gtk::accessible::Property::Label(close_label)]);
        close.set_child(Some(&gtk::Image::from_icon_name("window-close-symbolic")));
        let weak_ui = Rc::downgrade(ui);
        close.connect_clicked(move |_| {
            let weak = weak_ui.clone();
            glib::idle_add_local_once(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.close_pill(index);
                }
            });
        });
        pill.set_end_widget(Some(&close));

        let click = gtk::GestureClick::new();
        click.set_button(1);
        let weak_ui = Rc::downgrade(ui);
        click.connect_released(move |gesture, _, _, _| {
            let state = gesture.current_event_state();
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
            let weak = weak_ui.clone();
            glib::idle_add_local_once(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.pill_clicked(index, ctrl, shift);
                }
            });
        });
        pill.add_controller(click);

        let right = gtk::GestureClick::new();
        right.set_button(3);
        let weak_ui = Rc::downgrade(ui);
        let anchor = pill.clone().upcast::<gtk::Widget>();
        right.connect_pressed(move |_, _, x, y| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.pill_menu(index, &anchor, x, y);
            }
        });
        pill.add_controller(right);

        let drag = gtk::GestureDrag::new();
        let header_begin = self.clone();
        drag.connect_drag_begin(move |gesture, _, _| {
            if let Some((x, y)) = pointer_pos(gesture) {
                header_begin.drag_begin(index, x, y);
            }
        });
        let header_update = self.clone();
        drag.connect_drag_update(move |gesture, _, _| {
            let Some((x, y)) = pointer_pos(gesture) else {
                return;
            };
            let Some(state) = header_update.drag.get() else {
                return;
            };
            let dx = x - state.start_x;
            let dy = y - state.start_y;
            // Claim once the surface distance from the press passes the drag
            // threshold. Never on press: that would deny the click gesture.
            if let Some(pill) = gesture.widget()
                && pill.drag_check_threshold(0, 0, dx.round() as i32, dy.round() as i32)
                && gesture.set_state(gtk::EventSequenceState::Claimed)
            {
                crate::log!("drag", "claimed the sequence at dx {dx:.1}");
            }
            header_update.drag_move(x);
        });
        let header_end = self.clone();
        drag.connect_drag_end(move |gesture, _, _| {
            if let Some((x, _)) = pointer_pos(gesture) {
                header_end.drag_move(x);
            }
            header_end.drag_end();
        });
        let header_cancel = self.clone();
        drag.connect_cancel(move |_, _| {
            crate::log!("drag", "cancel");
            header_cancel.drag_cancel();
        });
        pill.add_controller(drag);

        let wrapper = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        wrapper.add_css_class("gl-pill-wrap");
        wrapper.set_valign(gtk::Align::Center);
        wrapper.append(&pill);
        wrapper.upcast()
    }

    fn make_accordion(self: &Rc<Self>, ui: &Rc<EditorWindow>, views: &[GroupView]) -> gtk::Widget {
        let pill = gtk::CenterBox::new();
        pill.add_css_class("gl-pill");
        pill.add_css_class("accordion");
        pill.set_valign(gtk::Align::Center);
        let count: usize = views.iter().map(|view| view.tabs.len()).sum();
        let label = gtk::Label::new(Some(&format!("{count} tabs")));
        pill.set_center_widget(Some(&label));
        pill.set_can_focus(true);

        let popover = gtk::Popover::new();
        popover.set_parent(&pill);
        popover.set_has_arrow(false);
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.add_css_class("gl-menu");
        for (index, view) in views.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let choose = gtk::Button::new();
            choose.add_css_class("gl-menu-item");
            choose.set_hexpand(true);
            choose.set_child(Some(&tab_content(
                &TabView {
                    title: view.title.clone(),
                    active: view.active,
                    modified: view.modified,
                    admin: view.admin,
                },
                48,
            )));
            let weak_ui = Rc::downgrade(ui);
            let weak_popover = popover.clone();
            choose.connect_clicked(move |_| {
                weak_popover.popdown();
                let weak = weak_ui.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.pill_clicked(index, false, false);
                    }
                });
            });
            row.append(&choose);

            let close = gtk::Button::new();
            close.add_css_class("gl-pill-close");
            close.set_valign(gtk::Align::Center);
            close.set_tooltip_text(Some("Close"));
            close.update_property(&[gtk::accessible::Property::Label("Close")]);
            close.set_child(Some(&gtk::Image::from_icon_name("window-close-symbolic")));
            let weak_ui = Rc::downgrade(ui);
            let weak_popover = popover.clone();
            close.connect_clicked(move |_| {
                weak_popover.popdown();
                let weak = weak_ui.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.close_pill(index);
                    }
                });
            });
            row.append(&close);
            menu.append(&row);
        }

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-menu-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_propagate_natural_width(true);
        scroller.set_overlay_scrolling(false);
        scroller.set_max_content_height(scaled(MENU_MAX_H, self.scale.get()));
        scroller.set_child(Some(&menu));
        popover.set_child(Some(&scroller));

        let click = gtk::GestureClick::new();
        click.set_button(1);
        let weak_popover = popover.clone();
        click.connect_released(move |_, _, _, _| weak_popover.popup());
        pill.add_controller(click);

        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_popover = popover.clone();
        key.connect_key_pressed(move |_, keyval, _, _| {
            if matches!(
                keyval,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space
            ) {
                weak_popover.popup();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        pill.add_controller(key);

        let weak_popover = popover.clone();
        pill.connect_destroy(move |_| {
            weak_popover.popdown();
            weak_popover.unparent();
        });

        let wrapper = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        wrapper.add_css_class("gl-pill-wrap");
        wrapper.set_valign(gtk::Align::Center);
        wrapper.append(&pill);

        wrapper.upcast()
    }

    fn drag_begin(self: &Rc<Self>, index: usize, pointer_x: f64, pointer_y: f64) {
        let base = index as f64 * self.pitch();
        self.drag.set(Some(DragState {
            index,
            start_x: pointer_x,
            start_y: pointer_y,
            base,
            to: index,
        }));
        let pill = self.pills.borrow().get(index).cloned();
        if let Some(pill) = pill {
            // Raise with insert_after; never unparent during a drag.
            pill.insert_after(&self.strip, self.strip.last_child().as_ref());
            self.strip.move_(&pill, base, 0.0);
        }
    }

    fn drag_move(self: &Rc<Self>, pointer_x: f64) {
        let Some(drag) = self.drag.get() else {
            return;
        };
        let count = self.pills.borrow().len();
        let layout = css::drag_layout(drag.index, pointer_x - drag.start_x, self.pitch(), count);
        let dragged = self.pills.borrow().get(drag.index).cloned();
        if let Some(pill) = dragged {
            self.strip.move_(&pill, drag.base + layout.offset, 0.0);
        }
        if layout.to != drag.to {
            let pills: Vec<gtk::Widget> = self.pills.borrow().clone();
            for (index, slide) in layout.slides.iter().enumerate() {
                if index != drag.index
                    && let Some(pill) = pills.get(index)
                {
                    set_slide(pill, *slide);
                }
            }
        }
        self.drag.set(Some(DragState {
            to: layout.to,
            ..drag
        }));
    }

    fn drag_end(self: &Rc<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        // Rebuild after the gesture's handler returns: it removes the widget
        // the gesture fired on.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(header) = weak.upgrade() else {
                return;
            };
            let Some(ui) = header.window_ui() else {
                return;
            };
            if drag.to != drag.index {
                ui.state().dispatch(
                    Caller::Ui,
                    Invocation::new("tab.move")
                        .arg("from", drag.index as i64)
                        .arg("to", drag.to as i64),
                );
                crate::log!("tabs", "moved pill {} to {}", drag.index, drag.to);
            } else {
                header.refresh(&ui);
            }
        });
    }

    fn drag_cancel(self: &Rc<Self>) {
        self.drag.set(None);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(header) = weak.upgrade()
                && let Some(ui) = header.window_ui()
            {
                header.refresh(&ui);
            }
        });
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
        let config = ui.state().config();
        let language_id = ui.current_language_id();
        let spelling_on = config.spelling_enabled_for(language_id.as_deref());
        let spelling_language = config.spelling_language_for(language_id.as_deref());

        menu.append(&heading("Gimbal Text"));
        menu.append(&self.menu_item(&ui, "New Tab", "tab.new", &popover));
        menu.append(&self.menu_item(&ui, "New Window", "window.new", &popover));

        menu.append(&rule());
        menu.append(&heading("File"));
        menu.append(&self.menu_item(&ui, "Open…", "file.open", &popover));
        menu.append(&self.menu_item(&ui, "Save", "file.save", &popover));
        menu.append(&self.menu_item(&ui, "Save As…", "file.save-as", &popover));
        menu.append(&self.menu_item(&ui, "Save All", "file.save-all", &popover));
        let recent = ui.recent_files();
        if !recent.is_empty() {
            menu.append(&note("Open Recent"));
            for (name, path) in recent {
                menu.append(
                    &self.menu_invocation(
                        &ui,
                        &name,
                        Invocation::new("file.open-path")
                            .arg("path", path.to_string_lossy().into_owned()),
                        &popover,
                        None,
                    ),
                );
            }
        }
        if ui.current_path().is_some() {
            menu.append(&self.menu_item(&ui, "Reload from Disk", "file.reload", &popover));
        }
        menu.append(&self.menu_item(&ui, "Close Tab", "tab.close", &popover));

        menu.append(&rule());
        menu.append(&heading("Project"));
        menu.append(&self.menu_item(&ui, "Open Folder…", "project.open-dialog", &popover));
        if let Some(root) = ui.project_root() {
            menu.append(&note(&root.to_string_lossy()));
            menu.append(&self.menu_item(
                &ui,
                "Reveal Active File",
                "project.reveal-active-file",
                &popover,
            ));
            menu.append(&self.menu_item(&ui, "Close Folder", "project.close", &popover));
        }
        let recent_folders = ui.recent_folders();
        if !recent_folders.is_empty() {
            menu.append(&note("Recent Folders"));
            for (name, path) in recent_folders {
                menu.append(
                    &self.menu_invocation(
                        &ui,
                        &name,
                        Invocation::new("project.open")
                            .arg("path", path.to_string_lossy().into_owned()),
                        &popover,
                        None,
                    ),
                );
            }
        }

        menu.append(&rule());
        menu.append(&heading("Session"));
        menu.append(&note(&ui.state().session_name()));
        menu.append(&self.menu_item(&ui, "Sessions…", "session.manage", &popover));
        let save_session = gtk::Button::with_label("Save Session As…");
        save_session.add_css_class("gl-menu-item");
        save_session.set_halign(gtk::Align::Fill);
        {
            let ui = ui.clone();
            let popover = popover.clone();
            save_session.connect_clicked(move |_| {
                popover.popdown();
                crate::session_picker::prompt_save_as(ui.state(), &ui);
            });
        }
        menu.append(&save_session);

        menu.append(&rule());
        menu.append(&heading("View"));
        menu.append(&self.menu_toggle(
            &ui,
            "Sidebar",
            "view.sidebar",
            config.sidebar_visible,
            &popover,
        ));
        menu.append(&self.menu_toggle(
            &ui,
            "Show Ignored Files",
            "view.show-ignored",
            config.show_ignored,
            &popover,
        ));
        menu.append(&subheading("Appearance"));
        menu.append(&self.size_row(&ui, SizeKind::Scale));
        menu.append(&self.size_row(&ui, SizeKind::UiText));
        menu.append(&self.size_row(&ui, SizeKind::Editor));
        menu.append(&self.gap_row(&ui));
        menu.append(&self.opacity_row(&ui));
        menu.append(&self.reading_row(&ui));

        menu.append(&rule());
        menu.append(&heading("Split"));
        menu.append(&self.menu_item(&ui, "Split View", "group.split", &popover));
        menu.append(&self.menu_item(&ui, "Add Column", "split.add-column", &popover));
        menu.append(&self.menu_item(&ui, "Show in New Tile", "split.show-in-new-tile", &popover));
        menu.append(&self.menu_item(&ui, "Open in Own Tab", "tab.open-in-own-tab", &popover));
        menu.append(&self.menu_item(&ui, "Focus Left", "split.focus-left", &popover));
        menu.append(&self.menu_item(&ui, "Focus Right", "split.focus-right", &popover));
        menu.append(&self.menu_item(&ui, "Focus Up", "split.focus-up", &popover));
        menu.append(&self.menu_item(&ui, "Focus Down", "split.focus-down", &popover));
        menu.append(&self.menu_item(&ui, "Move Tile Left", "split.move-tile-left", &popover));
        menu.append(&self.menu_item(&ui, "Move Tile Right", "split.move-tile-right", &popover));
        menu.append(&self.menu_item(&ui, "Move Tile Up", "split.move-tile-up", &popover));
        menu.append(&self.menu_item(&ui, "Move Tile Down", "split.move-tile-down", &popover));

        menu.append(&rule());
        menu.append(&heading("Editor"));
        menu.append(&self.menu_toggle(
            &ui,
            "Line Numbers",
            "view.line-numbers",
            config.line_numbers,
            &popover,
        ));
        menu.append(&self.menu_toggle(
            &ui,
            "Current Line",
            "view.current-line",
            config.highlight_current_line,
            &popover,
        ));
        menu.append(&self.menu_toggle(
            &ui,
            "Bracket Matching",
            "view.bracket-match",
            config.highlight_matching_brackets,
            &popover,
        ));
        menu.append(&self.menu_toggle(
            &ui,
            "Auto Indent",
            "view.auto-indent",
            config.auto_indent,
            &popover,
        ));
        menu.append(&self.menu_toggle(
            &ui,
            "Show Whitespace",
            "view.show-whitespace",
            config.show_whitespace,
            &popover,
        ));
        let wrap = match config.word_wrap {
            None => "Automatic",
            Some(true) => "On",
            Some(false) => "Off",
        };
        let wrap_hint = config
            .accelerator("view.word-wrap")
            .map(|accelerator| accelerator_label(&accelerator));
        menu.append(&self.menu_invocation(
            &ui,
            &format!("Word Wrap: {wrap}"),
            Invocation::new("view.word-wrap"),
            &popover,
            wrap_hint,
        ));
        menu.append(&self.menu_item(&ui, "Go to Line…", "view.goto-line", &popover));
        menu.append(&self.menu_toggle(&ui, "Vim Mode", "view.vim-mode", config.vim_mode, &popover));
        drop(config);

        menu.append(&rule());
        menu.append(&heading("Search"));
        menu.append(&self.menu_item(&ui, "Find…", "edit.find", &popover));
        menu.append(&self.menu_item(&ui, "Replace…", "edit.replace", &popover));
        menu.append(&self.menu_item(&ui, "Find Next", "edit.find-next", &popover));
        menu.append(&self.menu_item(&ui, "Find Previous", "edit.find-previous", &popover));

        menu.append(&rule());
        menu.append(&heading("Line Endings"));
        let current_newline = ui.current_newline();
        for ending in LineEnding::ALL {
            menu.append(&self.menu_line_ending(
                &ui,
                ending,
                current_newline == Some(ending),
                &popover,
            ));
        }

        menu.append(&rule());
        menu.append(&heading("Encoding"));
        let current_encoding = ui.current_encoding();
        let encoding_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let mut seen = BTreeSet::new();
        for encoding in sourceview5::Encoding::all() {
            let charset = encoding.charset().to_string();
            if !seen.insert(charset.clone()) {
                continue;
            }
            let name = encoding.name().to_string();
            let label = if name == charset {
                name
            } else {
                format!("{name} ({charset})")
            };
            let current = current_encoding.as_deref() == Some(charset.as_str());
            encoding_box
                .append(&self.menu_reopen_encoding(&ui, &label, &charset, current, &popover));
        }
        let encoding_scroller = menu_scroller(ui.state().scale());
        encoding_scroller.set_child(Some(&encoding_box));
        menu.append(&encoding_scroller);

        menu.append(&rule());
        menu.append(&heading("Spelling"));
        menu.append(&self.menu_invocation(
            &ui,
            "Spell Check",
            Invocation::new("spell.toggle"),
            &popover,
            Some(if spelling_on { "On" } else { "Off" }.to_string()),
        ));
        let languages = spell::languages();
        if languages.is_empty() {
            menu.append(&note("No dictionaries found."));
        } else {
            let language_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let default = spell::default_language();
            if let Some(default) = &default {
                let current = spelling_language.as_deref() == Some(default.as_str());
                language_box.append(&self.menu_spell_language(
                    &ui,
                    &format!("Default ({default})"),
                    default,
                    current,
                    &popover,
                ));
            }
            for (code, name) in languages {
                if default.as_deref() == Some(code.as_str()) {
                    continue;
                }
                let current = spelling_language.as_deref() == Some(code.as_str());
                language_box
                    .append(&self.menu_spell_language(&ui, &name, &code, current, &popover));
            }
            let language_scroller = menu_scroller(ui.state().scale());
            language_scroller.set_child(Some(&language_box));
            menu.append(&language_scroller);
        }

        menu.append(&rule());
        menu.append(&heading("Syntax Colours"));
        let current = ui.state().look.color_scheme();
        let reading_on = ui.state().look.reading().is_reading();
        menu.append(&self.menu_scheme(
            &ui,
            "Follow desktop",
            FOLLOW_DESKTOP,
            current == FOLLOW_DESKTOP,
            !reading_on,
            &popover,
        ));
        let scheme_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for (id, name) in ui.state().look.scheme_ids() {
            scheme_box.append(&self.menu_scheme(
                &ui,
                &name,
                &id,
                current.as_str() == id,
                !reading_on,
                &popover,
            ));
        }
        let scheme_scroller = gtk::ScrolledWindow::new();
        scheme_scroller.add_css_class("gl-menu-scroll");
        scheme_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scheme_scroller.set_propagate_natural_height(true);
        scheme_scroller.set_max_content_height(scaled(MENU_MAX_H, ui.state().scale()));
        scheme_scroller.set_child(Some(&scheme_box));
        menu.append(&scheme_scroller);

        menu.append(&rule());
        menu.append(&self.menu_item(&ui, "Quit", "app.quit", &popover));

        // The whole menu scrolls inside the window: at scale 2.00 and text
        // 2.00 its rows are far taller than a screen. The inner encoding,
        // spelling and scheme lists keep their own shorter scroll areas.
        let menu_scroller = gtk::ScrolledWindow::new();
        menu_scroller.add_css_class("gl-menu-scroll");
        menu_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        menu_scroller.set_propagate_natural_height(true);
        menu_scroller.set_propagate_natural_width(true);
        menu_scroller.set_max_content_height(css::menu_panel_height(
            ui.gtk_window().height(),
            ui.state().scale(),
        ));
        menu_scroller.set_child(Some(&menu));
        popover.set_child(Some(&menu_scroller));
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
    }

    /// One −/value/+ row for the View section. The buttons dispatch the named
    /// commands; none of them pops the menu down, so a size can be stepped
    /// several times. The percentage resets its setting to 100 %.
    fn size_row(self: &Rc<Self>, ui: &Rc<EditorWindow>, kind: SizeKind) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-size-row");

        let name = gtk::Label::new(Some(kind.label()));
        name.add_css_class("gl-size-name");
        name.set_xalign(0.0);
        row.append(&name);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);

        let minus = size_button("−", &format!("Smaller {}", kind.label()));
        let value = gtk::Button::with_label(&size_percent(kind.value(ui)));
        value.add_css_class("gl-size-value");
        value.set_tooltip_text(Some(&format!("Reset {} to 100 %", kind.label())));
        value.update_property(&[gtk::accessible::Property::Label(&format!(
            "Reset {} to 100 percent",
            kind.label()
        ))]);
        let plus = size_button("+", &format!("Larger {}", kind.label()));
        let group = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        group.add_css_class("gl-size-group");
        group.set_halign(gtk::Align::End);
        group.append(&minus);
        group.append(&value);
        group.append(&plus);
        row.append(&group);

        for (button, command) in [(&minus, kind.smaller()), (&plus, kind.larger())] {
            let weak = Rc::downgrade(ui);
            let value = value.clone();
            button.connect_clicked(move |_| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                ui.state().dispatch(Caller::Ui, Invocation::new(command));
                value.set_label(&size_percent(kind.value(&ui)));
            });
        }
        let weak = Rc::downgrade(ui);
        let value_label = value.clone();
        value.connect_clicked(move |_| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.state()
                .dispatch(Caller::Ui, Invocation::new(kind.reset()));
            value_label.set_label(&size_percent(kind.value(&ui)));
        });
        row
    }

    /// The Pane Gap row: the same −/value/+ shape as the size rows, in px.
    /// The value resets to 16 px, and the menu stays open while stepping.
    fn gap_row(self: &Rc<Self>, ui: &Rc<EditorWindow>) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-size-row");

        let name = gtk::Label::new(Some("Pane Gap"));
        name.add_css_class("gl-size-name");
        name.set_xalign(0.0);
        row.append(&name);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);

        let minus = size_button("−", "Smaller Pane Gap");
        let value = gtk::Button::with_label(&format!("{} px", ui.state().split_gap()));
        value.add_css_class("gl-size-value");
        value.set_tooltip_text(Some("Reset Pane Gap to 16 px"));
        value.update_property(&[gtk::accessible::Property::Label(
            "Reset Pane Gap to 16 pixels",
        )]);
        let plus = size_button("+", "Larger Pane Gap");
        let group = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        group.add_css_class("gl-size-group");
        group.set_halign(gtk::Align::End);
        group.append(&minus);
        group.append(&value);
        group.append(&plus);
        row.append(&group);

        for (button, command) in [
            (&minus, "view.split-gap-smaller"),
            (&plus, "view.split-gap-larger"),
        ] {
            let weak = Rc::downgrade(ui);
            let value = value.clone();
            button.connect_clicked(move |_| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                ui.state().dispatch(Caller::Ui, Invocation::new(command));
                value.set_label(&format!("{} px", ui.state().split_gap()));
            });
        }
        let weak = Rc::downgrade(ui);
        let value_label = value.clone();
        value.connect_clicked(move |_| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.state()
                .dispatch(Caller::Ui, Invocation::new("view.split-gap-reset"));
            value_label.set_label(&format!("{} px", ui.state().split_gap()));
        });
        row
    }

    /// The Opacity row: a 50–100 % scale in 5 % steps. Moving it previews the
    /// new translucency in every window at once; the value is persisted once the
    /// movement settles, through `view.set-opacity` (5 % steps, the config's
    /// range). A menu that closes mid-drag still saves the last value.
    fn opacity_row(self: &Rc<Self>, ui: &Rc<EditorWindow>) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-opacity-row");

        let name = gtk::Label::new(Some("Opacity"));
        name.add_css_class("gl-size-name");
        name.set_xalign(0.0);
        row.append(&name);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);

        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 50.0, 100.0, 5.0);
        scale.add_css_class("gl-opacity-scale");
        scale.set_draw_value(true);
        scale.set_value_pos(gtk::PositionType::Right);
        scale.set_digits(0);
        scale.set_format_value_func(|_, value| format!("{value:.0} %"));
        scale.set_size_request(scaled(200.0, ui.state().scale()), -1);
        scale.set_value((ui.state().opacity() * 100.0).round());
        scale.set_tooltip_text(Some("Window opacity"));
        scale.update_property(&[gtk::accessible::Property::Label("Opacity")]);
        row.append(&scale);

        let weak = Rc::downgrade(ui);
        scale.connect_value_changed(move |scale| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let value = scale.value().round() / 100.0;
            ui.state().preview_opacity(value);
            // Only the last change of a drag persists: an earlier timeout
            // sees a different slider value and does nothing.
            let scale = scale.clone();
            let weak = Rc::downgrade(&ui);
            glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                if (scale.value().round() / 100.0 - value).abs() > f64::EPSILON {
                    return;
                }
                ui.state().dispatch(
                    Caller::Ui,
                    Invocation::new("view.set-opacity").arg("value", value),
                );
            });
        });

        // The other half of the debug hook above: moving the scale through
        // `set_value` runs the same `value-changed` handler a drag does.
        #[cfg(debug_assertions)]
        if let Ok(percent) = std::env::var("GIMBAL_TEXT_TEST_OPACITY") {
            let scale = scale.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
                if let Ok(percent) = percent.parse::<f64>() {
                    scale.set_value(percent);
                }
            });
        }
        row
    }

    /// The Reading Colours row: the menu's segmented toggle look, so the
    /// current choice is marked. The change is live and the menu stays open.
    fn reading_row(self: &Rc<Self>, ui: &Rc<EditorWindow>) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-size-row");

        let name = gtk::Label::new(Some("Reading Colours"));
        name.add_css_class("gl-size-name");
        name.set_xalign(0.0);
        row.append(&name);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);

        let segments = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        segments.add_css_class("gl-segments");
        let current = ui.state().reading_colors();
        let mut group: Option<gtk::ToggleButton> = None;
        for value in READING_COLORS {
            let label = match *value {
                READING_GRAY => "Light on Gray",
                READING_PAPER => "Dark on White",
                READING_THEME => "Theme",
                _ => "Theme",
            };
            let button = gtk::ToggleButton::with_label(label);
            button.add_css_class("gl-segment");
            button.set_tooltip_text(Some(label));
            button.update_property(&[gtk::accessible::Property::Label(label)]);
            button.set_active(current == *value);
            match &group {
                Some(group) => button.set_group(Some(group)),
                None => group = Some(button.clone()),
            }
            let state = ui.state().clone();
            let value = *value;
            button.connect_clicked(move |_| {
                state.dispatch(
                    Caller::Ui,
                    Invocation::new("view.reading-colors").arg("value", value),
                );
            });
            segments.append(&button);
        }
        row.append(&segments);
        row
    }

    fn menu_item(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        command: &str,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        let hint = ui
            .state()
            .config()
            .accelerator(command)
            .map(|accelerator| accelerator_label(&accelerator));
        self.menu_invocation(ui, label, Invocation::new(command), popover, hint)
    }

    fn menu_toggle(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        command: &str,
        on: bool,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        self.menu_toggle_hint(ui, label, command, if on { "On" } else { "Off" }, popover)
    }

    fn menu_toggle_hint(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        command: &str,
        hint: &str,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        self.menu_invocation(
            ui,
            label,
            Invocation::new(command),
            popover,
            Some(hint.to_string()),
        )
    }

    fn menu_scheme(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        id: &str,
        current: bool,
        enabled: bool,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        let button = self.menu_invocation(
            ui,
            label,
            Invocation::new("view.color-scheme").arg("scheme", id),
            popover,
            current.then(|| "•".to_string()),
        );
        if !enabled {
            button.set_sensitive(false);
            button.set_tooltip_text(Some("Reading colours are on"));
        }
        button
    }

    fn menu_line_ending(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        ending: LineEnding,
        current: bool,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        self.menu_invocation(
            ui,
            ending.label(),
            Invocation::new("file.line-ending").arg("ending", ending.as_config()),
            popover,
            current.then(|| "•".to_string()),
        )
    }

    fn menu_reopen_encoding(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        charset: &str,
        current: bool,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        self.menu_invocation(
            ui,
            label,
            Invocation::new("file.reopen-encoding").arg("encoding", charset),
            popover,
            current.then(|| "•".to_string()),
        )
    }

    fn menu_spell_language(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        language: &str,
        current: bool,
        popover: &gtk::Popover,
    ) -> gtk::Button {
        self.menu_invocation(
            ui,
            label,
            Invocation::new("spell.language").arg("language", language),
            popover,
            current.then(|| "•".to_string()),
        )
    }

    fn menu_invocation(
        self: &Rc<Self>,
        ui: &Rc<EditorWindow>,
        label: &str,
        invocation: Invocation,
        popover: &gtk::Popover,
        hint: Option<String>,
    ) -> gtk::Button {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let text = gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build();
        row.append(&text);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);
        if let Some(hint) = hint {
            let hint = gtk::Label::new(Some(&hint));
            hint.add_css_class("gl-menu-accelerator");
            row.append(&hint);
        }
        let button = gtk::Button::new();
        button.add_css_class("gl-menu-item");
        button.set_child(Some(&row));
        button.set_hexpand(true);
        button.set_tooltip_text(Some(label));
        let state = ui.state().clone();
        let popover = popover.clone();
        button.connect_clicked(move |_| {
            popover.popdown();
            state.dispatch(Caller::Ui, invocation.clone());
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
        let total = left.len() + right.len();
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
        self.win_button_total.set(total);
        log::write_line(
            "header",
            format_args!(
                "window buttons: {} left, {} right (layout {layout:?}, caps {caps:?})",
                self.win_left.observe_children().n_items(),
                self.win_right.observe_children().n_items()
            ),
            true,
        );
        self.refresh(ui);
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

pub(crate) fn tab_content(view: &TabView, max_chars: i32) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.set_valign(gtk::Align::Center);
    if view.modified {
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("gl-tab-dot");
        dot.set_valign(gtk::Align::Center);
        content.append(&dot);
    }
    if view.admin {
        let shield = gtk::Image::from_icon_name("security-high-symbolic");
        shield.add_css_class("gl-tab-shield");
        shield.set_valign(gtk::Align::Center);
        shield.set_tooltip_text(Some("Saved as administrator"));
        content.append(&shield);
    }
    let label = gtk::Label::builder()
        .label(css::tab_title(&view.title, max_chars))
        .ellipsize(pango::EllipsizeMode::End)
        .max_width_chars(max_chars)
        .build();
    content.append(&label);
    content
}

fn set_slide(widget: &gtk::Widget, offset: f64) {
    widget.remove_css_class("slide-left");
    widget.remove_css_class("slide-right");
    if offset < 0.0 {
        widget.add_css_class("slide-left");
    } else if offset > 0.0 {
        widget.add_css_class("slide-right");
    }
}

fn pointer_pos(gesture: &gtk::GestureDrag) -> Option<(f64, f64)> {
    gesture.last_event(None)?.position()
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

/// A compact − or + button in a menu size row.
fn size_button(label: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("gl-size-button");
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
}

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("gl-menu-item");
    label.set_xalign(0.0);
    label
}

/// A small grouping label inside a menu section (the View section's
/// "Appearance"), quieter than a heading and not clickable.
fn subheading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("gl-menu-note");
    label.set_xalign(0.0);
    label
}

fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::Middle)
        .max_width_chars(32)
        .build();
    label.add_css_class("gl-menu-note");
    label.set_tooltip_text(Some(text));
    label
}

fn rule() -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
    line.add_css_class("gl-rule");
    line.set_margin_top(scaled(GAP_S, 1.0));
    line.set_margin_bottom(scaled(GAP_S, 1.0));
    line
}

fn menu_scroller(scale: f64) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::new();
    scroller.add_css_class("gl-menu-scroll");
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(scaled(MENU_MAX_H, scale));
    scroller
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
            "equal" => "=".to_string(),
            "KP_Add" => "+".to_string(),
            "KP_Subtract" => "−".to_string(),
            "Page_Up" => "PgUp".to_string(),
            "Page_Down" => "PgDn".to_string(),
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
        assert_eq!(accelerator_label("<Control>equal"), "Ctrl+=");
        assert_eq!(accelerator_label("<Control>KP_Add"), "Ctrl++");
        assert_eq!(accelerator_label("<Control>Page_Up"), "Ctrl+PgUp");
        assert_eq!(accelerator_label("<Control>Page_Down"), "Ctrl+PgDn");
        assert_eq!(accelerator_label("<Control><Shift>s"), "Ctrl+Shift+S");
        assert_eq!(accelerator_label("<Alt>F4"), "Alt+F4");
    }

    #[test]
    fn the_motion_setting_is_the_shared_one() {
        assert_eq!(crate::look::motion::ms(200), 300);
        assert_eq!(ICON_HEADER_SMALL, 24.0);
    }

    #[test]
    fn size_percentages_read_like_the_menu() {
        assert_eq!(size_percent(1.0), "100 %");
        assert_eq!(size_percent(2.0), "200 %");
        assert_eq!(size_percent(0.75), "75 %");
        assert_eq!(size_percent(1.3), "130 %");
    }
}
