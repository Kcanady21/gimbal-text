// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/frame.rs
//! M2e: which window shell to build, and what actually decorates it.
//!
//! `gimbal` is today's libadwaita window with Gimbal Text's own Minimize,
//! Maximize and Close. `desktop` is a plain `gtk::ApplicationWindow` with no
//! titlebar of its own, so GTK takes its server-decorated path and the
//! compositor (Mango, through KDE's server-decoration protocol) draws the bar.
//! GTK 4 does not implement `xdg-decoration`; it implements
//! `org_kde_kwin_server_decoration`, which is what is detected here. No
//! `unsafe` is needed: the `csd` class records GTK's own decision.

use gt_core::config::TitleBarMode;
use gtk::prelude::*;

/// The kind of window built for one title-bar choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleBarShell {
    Gimbal,
    Desktop,
}

/// What actually decorates a built window. `FallbackButtons` is a `Desktop`
/// window on which GTK still took the client-decorated path; Gimbal Text then
/// shows its own buttons so a window can never have neither a bar nor buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowDecoration {
    /// Gimbal Text's own Minimize, Maximize and Close.
    GimbalButtons,
    /// The compositor's bar; Gimbal Text draws no window buttons.
    CompositorBar,
    /// The compositor offered bars but GTK stayed client-decorated.
    FallbackButtons,
}

/// The window type to build. `Desktop` is only possible where the compositor
/// offers KDE's server-decoration protocol; everywhere else Gimbal Text builds
/// its own window and keeps its own buttons.
pub fn title_bar_shell(mode: TitleBarMode, compositor_can_draw: bool) -> TitleBarShell {
    match mode {
        TitleBarMode::Desktop if compositor_can_draw => TitleBarShell::Desktop,
        _ => TitleBarShell::Gimbal,
    }
}

/// What a built window got, from the setting, whether the compositor can draw
/// bars, and whether GTK marked the realised window `csd`.
pub fn window_decoration(
    mode: TitleBarMode,
    compositor_can_draw: bool,
    gtk_client_decorated: bool,
) -> WindowDecoration {
    decoration_for_shell(
        title_bar_shell(mode, compositor_can_draw),
        gtk_client_decorated,
    )
}

/// The same decision once a window's shell is fixed. A plain GTK window can
/// still come out client-decorated when the compositor advertises the protocol
/// but defaults it to client mode.
pub fn decoration_for_shell(shell: TitleBarShell, gtk_client_decorated: bool) -> WindowDecoration {
    match shell {
        TitleBarShell::Gimbal => WindowDecoration::GimbalButtons,
        TitleBarShell::Desktop if gtk_client_decorated => WindowDecoration::FallbackButtons,
        TitleBarShell::Desktop => WindowDecoration::CompositorBar,
    }
}

/// Whether GTK marked the window client-decorated. `gtk_window_enable_csd`
/// adds `csd` on a composited display and `solid-csd` otherwise
/// (gtk-4.22.4:gtk/gtkwindow.c:3147-3162); it removes both otherwise
/// (:3213-3214). Reading the class is the supported way to see GTK's choice;
/// `gdk_wayland_display_prefers_ssd` has no Rust binding in
/// gdk4-wayland-sys 0.11.5.
pub fn gtk_client_decorated(window: &gtk::Window) -> bool {
    window.has_css_class("csd") || window.has_css_class("solid-csd")
}

/// Whether the compositor offers KDE's server-decoration manager. GDK uses it
/// to decide that it prefers server-side decorations: GTK 4 does not implement
/// `xdg-decoration`, but Mango's `org_kde_kwin_server_decoration_manager`
/// makes a plain GTK window take the server-decorated path. Broadway, X11 and
/// GNOME report no wayland display, so they answer `false` and the Settings
/// row is hidden.
pub fn compositor_draws_title_bars() -> bool {
    let Some(display) = gtk::gdk::Display::default() else {
        return false;
    };
    display
        .downcast::<gdk4_wayland::WaylandDisplay>()
        .is_ok_and(|display| display.query_registry("org_kde_kwin_server_decoration_manager"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::config::TitleBarMode::{Desktop, Gimbal};

    #[test]
    fn every_title_bar_combination_names_what_the_window_gets() {
        for compositor in [false, true] {
            for decorated in [false, true] {
                assert_eq!(
                    window_decoration(Gimbal, compositor, decorated),
                    WindowDecoration::GimbalButtons,
                    "gimbal, compositor {compositor}, csd {decorated}"
                );
                assert_eq!(title_bar_shell(Gimbal, compositor), TitleBarShell::Gimbal);
            }
        }

        assert_eq!(title_bar_shell(Desktop, false), TitleBarShell::Gimbal);
        assert_eq!(
            window_decoration(Desktop, false, false),
            WindowDecoration::GimbalButtons
        );
        assert_eq!(
            window_decoration(Desktop, false, true),
            WindowDecoration::GimbalButtons
        );

        assert_eq!(title_bar_shell(Desktop, true), TitleBarShell::Desktop);
        assert_eq!(
            decoration_for_shell(TitleBarShell::Desktop, false),
            WindowDecoration::CompositorBar
        );
        assert_eq!(
            decoration_for_shell(TitleBarShell::Desktop, true),
            WindowDecoration::FallbackButtons
        );
        assert_eq!(
            window_decoration(Desktop, true, true),
            WindowDecoration::FallbackButtons
        );
        assert_eq!(
            window_decoration(Desktop, true, false),
            WindowDecoration::CompositorBar
        );
    }

    #[test]
    fn only_a_fallback_still_shows_gimbals_buttons() {
        for (decoration, buttons) in [
            (WindowDecoration::GimbalButtons, true),
            (WindowDecoration::FallbackButtons, true),
            (WindowDecoration::CompositorBar, false),
        ] {
            assert_eq!(
                matches!(
                    decoration,
                    WindowDecoration::GimbalButtons | WindowDecoration::FallbackButtons
                ),
                buttons,
                "{decoration:?}"
            );
        }
    }
}
