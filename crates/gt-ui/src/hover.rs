// SPDX-License-Identifier: GPL-3.0-or-later
//! M3b: the hover popover.
//!
//! A `gl-` popover near the word, rendered from the server's Markdown or plain
//! text. Its width is capped at about sixty characters of the editor font and
//! its height at half the view, so a long result scrolls instead of covering
//! the window. The triggering, cancellation and diagnostic precedence live in
//! `window.rs`; this module only owns the widget.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, pango};

pub struct HoverPopover {
    popover: gtk::Popover,
    label: gtk::Label,
    scroller: gtk::ScrolledWindow,
    pointer_inside: Rc<Cell<bool>>,
}

impl HoverPopover {
    pub fn new() -> Rc<Self> {
        let popover = gtk::Popover::new();
        popover.add_css_class("gl-hover");
        popover.set_has_arrow(false);
        popover.set_autohide(false);
        let label = gtk::Label::new(None);
        label.add_css_class("gl-hover-text");
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_xalign(0.0);
        label.set_yalign(0.0);
        label.set_selectable(false);
        label.set_max_width_chars(60);
        label.set_width_chars(20);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-hover-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&label));
        popover.set_child(Some(&scroller));
        let pointer_inside = Rc::new(Cell::new(false));
        let motion = gtk::EventControllerMotion::new();
        let enter = pointer_inside.clone();
        motion.connect_enter(move |_, _, _| enter.set(true));
        let leave = pointer_inside.clone();
        motion.connect_leave(move |_| leave.set(false));
        popover.add_controller(motion);
        // Between uses it hangs on nothing: the editor it was over may go.
        let closed = pointer_inside.clone();
        popover.connect_closed(move |popover| {
            closed.set(false);
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
        Rc::new(Self {
            popover,
            label,
            scroller,
            pointer_inside,
        })
    }

    /// Show at `rect` in `view`'s widget coordinates. `markup` is already
    /// escaped Pango markup.
    /// Nothing opens over an editor that isn't on screen: the answer came after
    /// the reader went elsewhere, and GTK crashes on a popover with no window.
    pub fn show(&self, view: &sourceview5::View, rect: gdk::Rectangle, markup: &str) {
        if !view.is_mapped() {
            return;
        }
        self.label.set_markup(markup);
        let half = (view.height() / 2).max(1);
        self.scroller.set_max_content_height(half);
        self.scroller.set_min_content_width(0);
        crate::popover::hang_on(&self.popover, view);
        self.popover.set_pointing_to(Some(&gdk::Rectangle::new(
            rect.x(),
            rect.y(),
            rect.width().max(1),
            rect.height().max(1),
        )));
        self.popover.popup();
    }

    pub fn hide(&self) {
        self.popover.popdown();
    }

    pub fn is_visible(&self) -> bool {
        self.popover.is_visible()
    }

    pub fn is_pointer_inside(&self) -> bool {
        self.pointer_inside.get()
    }
}
