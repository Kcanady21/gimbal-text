// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/layout.rs
//! Pure arithmetic for the project sidebar: its strip width, the collapse
//! animation frames and the toggle button's inset. The window applies the
//! results to the paned and the panel; nothing here touches a widget.

use crate::look::tokens::{GAP_2XL, GAP_M, GAP_S, ICON_NAV, LINE_MID, SIDEBAR_MIN, scaled};

/// The left panel's inset from the window's left and bottom edges.
pub fn inset(scale: f64) -> i32 {
    scaled(GAP_S, scale)
}

/// The paned position for a visible panel `width` px wide.
pub fn left_position(width: i32, scale: f64) -> i32 {
    inset(scale) + width
}

/// A visible panel width from the paned's position.
pub fn left_from_position(position: i32, scale: f64) -> i32 {
    (position - inset(scale)).max(0)
}

/// The collapsed strip: the same expand button with its `gap-s` padding, plus
/// the panel's `gap-m` padding and `line-mid` border.
pub fn strip_width(scale: f64) -> i32 {
    let button = scaled(ICON_NAV, scale) + 2 * scaled(GAP_S, scale);
    scaled(GAP_2XL, scale).max(button) + scaled(GAP_M, scale) + scaled(LINE_MID, scale)
}

/// The toggle button's inset from the panel's left edge when expanded.
pub fn panel_button_inset(scale: f64) -> i32 {
    scaled(GAP_M, scale) + scaled(LINE_MID, scale)
}

/// The toggle button's inset at collapse progress `p` (0 expanded, 1 strip).
/// It glides to the strip's centre while keeping its vertical position.
pub fn button_inset(scale: f64, progress: f64) -> i32 {
    let button = scaled(ICON_NAV, scale) + 2 * scaled(GAP_S, scale);
    let spare = (strip_width(scale) - button).max(0);
    let strip = (spare + 1) / 2;
    let panel = panel_button_inset(scale);
    (f64::from(panel) + f64::from(strip - panel) * progress.clamp(0.0, 1.0)).round() as i32
}

/// The visible width at `t` (0..=1) on the way from `start` to `end`.
pub fn motion_width(start: i32, end: i32, t: f64) -> i32 {
    let t = t.clamp(0.0, 1.0);
    (f64::from(start) + f64::from(end - start) * t).round() as i32
}

/// How far the sidebar is collapsed at a visible width: 0 at `expanded`, 1 at
/// the strip.
pub fn collapse_progress(width: i32, expanded: i32, scale: f64) -> f64 {
    let strip = strip_width(scale);
    let span = (expanded - strip).max(1);
    (f64::from(expanded - width) / f64::from(span)).clamp(0.0, 1.0)
}

/// The outline's opacity at progress `p`: full until the last 35 %, then
/// linear to zero at the strip.
pub fn outline_opacity(progress: f64) -> f64 {
    const FADE: f64 = 0.35;
    ((1.0 - progress.clamp(0.0, 1.0)) / FADE).clamp(0.0, 1.0)
}

/// The saved design width as screen pixels, never below the panel minimum.
pub fn expanded_width(saved: u32, scale: f64) -> i32 {
    scaled(f64::from(saved), scale).max(scaled(SIDEBAR_MIN, scale))
}

/// A dragged screen width as a design width, within the configured bounds.
pub fn design_width(screen: i32, scale: f64) -> u32 {
    if scale <= 0.0 {
        return gt_core::config::DEFAULT_SIDEBAR_WIDTH;
    }
    (f64::from(screen) / scale).round().max(0.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_is_wide_enough_for_the_button() {
        for scale in [0.5, 0.75, 1.0, 1.25] {
            let button = scaled(ICON_NAV, scale) + 2 * scaled(GAP_S, scale);
            assert!(strip_width(scale) >= button, "{scale}");
        }
        assert_eq!(panel_button_inset(1.0), 19);
    }

    #[test]
    fn motion_frames_are_linear_and_inclusive() {
        assert_eq!(motion_width(300, 51, 0.0), 300);
        assert_eq!(motion_width(300, 51, 1.0), 51);
        assert_eq!(motion_width(300, 51, 0.5), 176);
        assert_eq!(motion_width(51, 300, 0.0), 51);
        assert_eq!(motion_width(51, 300, 1.0), 300);
    }

    #[test]
    fn collapse_progress_reaches_one_at_the_strip() {
        let strip = strip_width(1.0);
        assert_eq!(collapse_progress(300, 300, 1.0), 0.0);
        assert_eq!(collapse_progress(strip, 300, 1.0), 1.0);
        assert!(collapse_progress(150, 300, 1.0) > 0.0);
        assert!(collapse_progress(150, 300, 1.0) < 1.0);
    }

    #[test]
    fn the_outline_fades_only_in_the_last_35_percent() {
        assert_eq!(outline_opacity(0.0), 1.0);
        assert_eq!(outline_opacity(0.65), 1.0);
        assert!((outline_opacity(0.8) - 0.571).abs() < 0.001);
        assert_eq!(outline_opacity(1.0), 0.0);
    }

    #[test]
    fn a_saved_width_never_falls_below_the_minimum() {
        assert_eq!(expanded_width(348, 1.0), 348);
        assert_eq!(expanded_width(10, 1.0), 300);
        assert_eq!(design_width(348, 1.0), 348);
        assert_eq!(design_width(174, 0.5), 348);
    }
}
