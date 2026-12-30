// SPDX-License-Identifier: GPL-3.0-or-later
//! Popovers, and how they come off the widget they hang on.
//!
//! GTK leaves a popover on its widget until somebody calls `unparent`. A
//! popover still there when a text view goes is worse than a leak:
//! `gtk_text_view_dispose` takes its children off one by one, doesn't know
//! this one, and tries again for ever (gtk-4.22.4/gtk/gtktextview.c).

use std::cell::Cell;

use gtk::glib;
use gtk::prelude::*;

/// Marks the popovers hung here. A text view has some of GTK's own as well,
/// which GTK takes off itself and must not lose before.
const OURS: &str = "gl-hung";

/// Take every popover hung here off `anchor`, which is going away.
pub(crate) fn take_down_all(anchor: &impl IsA<gtk::Widget>) {
    let mut child = anchor.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if widget.has_css_class(OURS)
            && let Ok(popover) = widget.downcast::<gtk::Popover>()
        {
            take_down(&popover);
        }
    }
}

/// Close `popover` and take it off its widget.
pub(crate) fn take_down(popover: &gtk::Popover) {
    popover.popdown();
    if popover.parent().is_some() {
        popover.unparent();
    }
}

/// Hang a popover that is made once and shown many times on `anchor`, taking
/// it off the widget it hung on before.
pub(crate) fn hang_on(popover: &gtk::Popover, anchor: &impl IsA<gtk::Widget>) {
    if popover.parent().as_ref() == Some(anchor.upcast_ref()) {
        return;
    }
    take_down(popover);
    popover.add_css_class(OURS);
    popover.set_parent(anchor);
}

/// Hang a popover that is made for one use on `anchor`. It comes off when it
/// closes, or when `anchor` goes away under it.
///
/// Whatever else listens for `closed` has to be connected before this. What
/// is inside the popover may hold it only weakly, or it holds itself.
pub(crate) fn hang_once(popover: &gtk::Popover, anchor: &impl IsA<gtk::Widget>) {
    let anchor = anchor.upcast_ref::<gtk::Widget>();
    popover.add_css_class(OURS);
    popover.set_parent(anchor);
    let weak = popover.downgrade();
    let anchor_gone = Cell::new(Some(anchor.connect_destroy(move |_| {
        if let Some(popover) = weak.upgrade() {
            take_down(&popover);
        }
    })));
    let anchor = anchor.downgrade();
    popover.connect_closed(move |popover| {
        if let (Some(anchor), Some(handler)) = (anchor.upgrade(), anchor_gone.take()) {
            anchor.disconnect(handler);
        }
        if popover.parent().is_some() {
            popover.unparent();
        }
        // `gtk_popover_popdown` still reads the popover after `closed`, so
        // the last reference may not go here (gtk-4.22.4/gtk/gtkpopover.c).
        let popover = popover.clone();
        glib::idle_add_local_once(move || drop(popover));
    });
}
