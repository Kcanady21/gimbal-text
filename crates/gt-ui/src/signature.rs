// SPDX-License-Identifier: GPL-3.0-or-later
//! M3b: the signature-help popover.
//!
//! It sits above the cursor line, never over the completion list. The active
//! parameter is bold in the signature label; the parameter's documentation and
//! a "1 of 3" footer follow. Up and Down cycle overloads while it is open and
//! the completion popup is not.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, pango};

pub struct SignaturePopover {
    popover: gtk::Popover,
    label: gtk::Label,
    footer: gtk::Label,
    scroller: gtk::ScrolledWindow,
}

impl SignaturePopover {
    pub fn new() -> Rc<Self> {
        let popover = gtk::Popover::new();
        popover.add_css_class("gl-signature");
        popover.set_has_arrow(false);
        popover.set_autohide(false);
        popover.set_position(gtk::PositionType::Top);
        let label = gtk::Label::new(None);
        label.add_css_class("gl-signature-text");
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_xalign(0.0);
        label.set_selectable(false);
        label.set_max_width_chars(72);
        let footer = gtk::Label::new(None);
        footer.add_css_class("gl-signature-footer");
        footer.set_xalign(0.0);
        footer.set_visible(false);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        body.append(&label);
        body.append(&footer);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-signature-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&body));
        popover.set_child(Some(&scroller));
        // Between uses it hangs on nothing: the editor it was over may go.
        popover.connect_closed(|popover| {
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
        Rc::new(Self {
            popover,
            label,
            footer,
            scroller,
        })
    }

    /// Show above `rect` in `view`'s widget coordinates. `markup` is escaped
    /// Pango markup; `footer` is the "1 of 3" line, or empty for none.
    /// Nothing opens over an editor that isn't on screen: the answer came after
    /// the reader went elsewhere, and GTK crashes on a popover with no window.
    pub fn show(&self, view: &sourceview5::View, rect: gdk::Rectangle, markup: &str, footer: &str) {
        if !view.is_mapped() {
            return;
        }
        self.label.set_markup(markup);
        self.footer.set_text(footer);
        self.footer.set_visible(!footer.is_empty());
        self.scroller
            .set_max_content_height((view.height() / 3).max(1));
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
}
