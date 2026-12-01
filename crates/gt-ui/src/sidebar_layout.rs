// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/layout.rs
//! Pure arithmetic for the project sidebar: its strip width, the collapse
//! animation frames and the toggle button's inset. The window applies the
//! results to the paned and the panel; nothing here touches a widget.

use crate::look::tokens::{
    EDITOR_MIN_W, GAP_2XL, GAP_M, GAP_S, ICON_NAV, LINE_MID, SIDEBAR_MIN, scaled,
};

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

/// The panel's border and `gap-m` padding on both sides. The pages are
/// measured in their own coordinates, so this is what turns a page minimum
/// into the panel width it needs.
pub fn panel_insets(scale: f64) -> i32 {
    2 * (scaled(GAP_M, scale) + scaled(LINE_MID, scale))
}

/// The panel's minimum width: `SIDEBAR_MIN` at this scale, or the widest
/// measured page plus the panel's insets, whichever is larger. The title row
/// (and its switch row when stacked) is measured like a page.
pub fn panel_minimum(scale: f64, files_min: i32, search_min: i32, title_min: i32) -> i32 {
    let widest = files_min.max(search_min).max(title_min).max(0);
    scaled(SIDEBAR_MIN, scale).max(widest + panel_insets(scale))
}

/// The saved design width as screen pixels, never below the measured panel
/// minimum. A saved width below the minimum is shown at the minimum; it is
/// never rewritten here. Only a drag writes `sidebar_width`.
pub fn expanded_width(saved: u32, scale: f64, minimum: i32) -> i32 {
    scaled(f64::from(saved), scale).max(minimum)
}

/// Whether the title row must put the Files | Search switch on its own row.
/// Every width is a measured pixel width; `gap` is the switch's margin.
pub fn title_stacks(
    available: i32,
    name_width: i32,
    switch_width: i32,
    slot_width: i32,
    gap: i32,
) -> bool {
    available < name_width + switch_width + slot_width + gap
}

/// The window's minimum content width: the panel at its minimum, its left
/// inset, the editor's minimum and the right inset. It grows with the scale
/// and with the panel's measured minimum, so a 2.00 window with large text
/// can still show both panes and the toolbar.
pub fn minimum_window_width(scale: f64, sidebar_minimum: i32) -> i32 {
    left_position(sidebar_minimum, scale) + scaled(EDITOR_MIN_W, scale) + inset(scale)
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
        assert_eq!(expanded_width(348, 1.0, 300), 348);
        assert_eq!(expanded_width(10, 1.0, 300), 300);
        assert_eq!(expanded_width(10, 1.0, 340), 340);
        assert_eq!(design_width(348, 1.0), 348);
        assert_eq!(design_width(174, 0.5), 348);
    }

    #[test]
    fn the_panel_minimum_is_the_widest_page_plus_its_insets() {
        // At 100 % the design minimum still wins: the search page is 232 and
        // the insets are 2 * (16 + 3), so 270 < 300.
        assert_eq!(panel_minimum(1.0, 98, 232, 193), 300);
        // At 50 % scale with large text the measured search page is wider than
        // SIDEBAR_MIN * 0.5 = 150: 182 + 2 * (8 + 2) = 202.
        assert_eq!(panel_minimum(0.5, 80, 182, 160), 202);
        assert!(panel_minimum(0.5, 80, 182, 160) > scaled(SIDEBAR_MIN, 0.5));
    }

    #[test]
    fn the_title_switch_stacks_only_when_the_measured_widths_do_not_fit() {
        assert!(!title_stacks(300, 120, 120, 48, 8));
        assert!(title_stacks(280, 120, 120, 48, 8));
    }

    #[test]
    fn the_minimum_window_fits_both_panes_at_every_scale() {
        // Both panes, the panel's inset and the right inset.
        assert_eq!(minimum_window_width(1.0, 300), 8 + 300 + 320 + 8);
        assert_eq!(minimum_window_width(2.0, 600), 16 + 600 + 640 + 16);
        assert_eq!(minimum_window_width(0.5, 150), 4 + 150 + 160 + 4);
        assert!(minimum_window_width(2.0, 600) > minimum_window_width(1.0, 300));
        assert_eq!(minimum_window_width(1.0, 360), 8 + 360 + 320 + 8);
    }
}
