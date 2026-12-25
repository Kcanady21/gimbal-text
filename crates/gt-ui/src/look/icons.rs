// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/icons.rs
//! The header's SVGs as shared `gtk::Svg` paintables.
//!
//! Loading a `-symbolic.svg` by name through the icon theme sends it down
//! GTK's older symbolic path, which ignores the `gpa:` slots and paints
//! everything in the text colour. `GtkSvg` implements
//! `GtkSymbolicPaintable`, so an image built with `Image::from_paintable`
//! passes its CSS `color` and `-gtk-icon-palette` to the SVG's slots instead
//! (gtk-4.22.4:gtk/gtkrendericon.c:97-134).
//!
//! The file-manager icons (folder, Save As, Discard) and their palettes were
//! removed in M1a; the five kept here are the window buttons, the new-tab
//! plus and the Save mark later parts use.
#![allow(dead_code)]

use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;

/// The float icon's front-window fill hides the window behind it.
pub const FLOAT_PALETTE: &str = "error @window_bg_color";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockupIcon {
    Save,
    Float,
    /// One window: Maximize. Float itself is the Restore mark.
    Maximize,
    Close,
    NewTab,
}

impl MockupIcon {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Save => include_bytes!("../../icons/gimbal-save-symbolic.svg"),
            Self::Float => include_bytes!("../../icons/float.svg"),
            Self::Maximize => include_bytes!("../../icons/gimbal-maximize-symbolic.svg"),
            Self::Close => include_bytes!("../../icons/close.svg"),
            Self::NewTab => include_bytes!("../../icons/gimbal-new-tab-symbolic.svg"),
        }
    }
}

thread_local! {
    /// One `Svg` per icon, shared by every image that draws it.
    static CACHE: RefCell<Vec<(MockupIcon, gtk::Svg)>> = const { RefCell::new(Vec::new()) };
}

/// The shared paintable for `icon`; built once on the GTK main thread.
pub fn svg(icon: MockupIcon) -> gtk::Svg {
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, svg)) = cache.iter().find(|(cached, _)| *cached == icon) {
            return svg.clone();
        }
        let svg = gtk::Svg::from_bytes(&glib::Bytes::from_static(icon.bytes()));
        cache.push((icon, svg.clone()));
        svg
    })
}

pub fn image(icon: MockupIcon) -> gtk::Image {
    let paintable = svg(icon);
    gtk::Image::from_paintable(Some(&paintable))
}

/// A bare `gl-icon-button` whose child is the SVG paintable.
pub fn button(icon: MockupIcon) -> gtk::Button {
    let button = gtk::Button::new();
    // The keyboard stays where it is, or the next space would press this.
    button.set_focus_on_click(false);
    button.add_css_class("gl-icon-button");
    button.set_child(Some(&image(icon)));
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kept_icon_is_embedded() {
        for icon in [
            MockupIcon::Save,
            MockupIcon::Float,
            MockupIcon::Maximize,
            MockupIcon::Close,
            MockupIcon::NewTab,
        ] {
            let bytes = icon.bytes();
            assert!(!bytes.is_empty(), "{icon:?} is empty");
            let text = std::str::from_utf8(bytes).expect("SVG is UTF-8");
            assert!(text.contains("<svg"), "{icon:?} is not an SVG");
        }
    }

    #[test]
    fn the_new_tab_icon_is_a_foreground_plus_in_a_circle() {
        let svg = std::str::from_utf8(MockupIcon::NewTab.bytes()).expect("SVG is UTF-8");
        assert!(svg.contains("viewBox=\"0 0 28.08 28.08\""));
        assert_eq!(svg.matches("gpa:stroke=\"foreground\"").count(), 3);
        assert_eq!(svg.matches("stroke-width=\"3\"").count(), 3);
        assert_eq!(svg.matches("stroke-linecap=\"round\"").count(), 2);
        assert!(svg.contains("<circle"), "the ring");
        assert!(!svg.contains("gpa:fill="));
        assert!(!svg.contains('#'));
        assert!(!svg.contains("rgb("));
    }

    #[test]
    fn the_close_icon_is_symbolic_with_foreground_strokes() {
        let svg = std::str::from_utf8(MockupIcon::Close.bytes()).expect("SVG is UTF-8");
        assert!(svg.contains("viewBox=\"0 0 28.08 28.08\""));
        assert_eq!(svg.matches("gpa:stroke=\"foreground\"").count(), 2);
        assert!(!svg.contains("gpa:fill="));
        assert!(!svg.contains('#'));
        assert!(!svg.contains("rgb("));
    }

    #[test]
    fn the_float_icon_maps_its_front_fill_and_has_no_literal_colour() {
        let svg = std::str::from_utf8(MockupIcon::Float.bytes()).expect("SVG is UTF-8");
        assert!(svg.contains("viewBox=\"0 0 28.08 25.12\""));
        assert!(svg.contains("id=\"front-window\""));
        assert!(svg.contains("gpa:fill=\"error\""));
        assert!(!svg.contains('#') && !svg.contains("rgb("));
        assert!(!FLOAT_PALETTE.contains('#') && !FLOAT_PALETTE.contains("rgb("));
    }
}
