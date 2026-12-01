// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/tokens.rs
//! The one design-token table and the one colour-role table.
//!
//! Only the tokens Gimbal Text uses are kept; the file-manager-only sizes
//! (grid cells, drive bars, sidebar, preview, pinned rows) were removed in
//! M1a. The names and values that remain are unchanged.
#![allow(dead_code)]

// Spacing and common control sizes.
pub const GAP_S: f64 = 8.0;
pub const GAP_M: f64 = 16.0;
pub const GAP_L: f64 = 24.0;
pub const GAP_XL: f64 = 32.0;
pub const GAP_2XL: f64 = 40.0;
pub const CONTROL_H: f64 = 50.0;
pub const HEADER_H: f64 = 96.0;
pub const HEADER_INSET: f64 = 24.0;

// Lines and corners.
pub const LINE_HAIR: f64 = 1.0;
pub const LINE_THIN: f64 = 2.0;
pub const LINE_MID: f64 = 3.0;
pub const RADIUS: f64 = 12.0;
pub const RADIUS_PILL: f64 = 999.0;
pub const RADIUS_ICON: f64 = 4.0;

// The body's rows, panels and grid cells.
pub const DIR_ROW_H: f64 = 32.0;
pub const SIDEBAR_W: f64 = 348.0;
pub const SIDEBAR_MIN: f64 = 300.0;
/// The editor keeps at least this much design width beside the sidebar, so
/// the window's minimum size never leaves a pane with nothing to show.
pub const EDITOR_MIN_W: f64 = 320.0;
pub const TILE_MIN_W: f64 = 576.0;
/// The editor part of a pane's minimum height: three default editor lines at
/// about 20 px each, plus the frame borders. The title bar and its rule are
/// added separately by [`tile_bar_height`] and the split's metrics.
pub const TILE_MIN_FRAME_H: f64 = 3.0 * 20.0 + 2.0 * LINE_THIN;
pub const SPLIT_SCROLL_EDGE: f64 = 48.0;

// The header's controls.
pub const PILL_W: f64 = 270.0;
pub const DEFAULT_W: i32 = 2560;
pub const DEFAULT_H: i32 = 1440;

/// The quick-open panel's width, in design pixels. Wide enough for a deep
/// path, narrow enough to leave the window visible around it.
pub const QUICK_W: f64 = 720.0;
/// The tallest the quick-open result list grows before it scrolls.
pub const QUICK_MAX_H: f64 = 320.0;

// Type.
pub const TEXT_TITLE: f64 = 32.0;
pub const TEXT_ITEM: f64 = 22.0;
pub const TEXT_CONTROL: f64 = 24.0;
pub const TEXT_ROW: f64 = 20.0;
pub const TEXT_MONO_ISH: f64 = 16.0;
/// The editor's base text size at zoom 1.00; `view.text-zoom-*` multiplies
/// it, and the config's `editor_zoom` persists the result.
pub const TEXT_EDITOR: f64 = 16.0;
pub const TEXT_SMALL: f64 = 14.0;
pub const TEXT_TINY: f64 = 12.0;

// The bottom status area (Vim's command bar and preview).
pub const STATUS_H: f64 = 40.0;
/// The tallest a scrolling menu list grows before it scrolls.
pub const MENU_MAX_H: f64 = 320.0;

// Icons.
pub const ICON_TAB_CLOSE: f64 = 28.0;
/// The pane title bar's own smaller ✕. A 20 px box keeps the bar slim while
/// staying comfortably clickable; the header pills keep `ICON_TAB_CLOSE`.
pub const ICON_PANE_CLOSE: f64 = 20.0;
pub const ICON_NAV: f64 = 32.0;
pub const ICON_HEADER_SMALL: f64 = 24.0;
pub const ICON_PIN: f64 = 24.0;

// The reading colours' fixed base colours (M2u, Kyle's request). These are
// the one deliberate exception to "colours come only from the theme": a
// reading scheme must keep its contrast whatever the desktop theme does.
// Both pairs give at least 12:1 text contrast:
//   gray  #353535 / #ffffff  12.27:1
//   paper #ffffff / #111111  18.88:1
pub const READING_GRAY_BG: &str = "#353535";
pub const READING_GRAY_FG: &str = "#ffffff";
pub const READING_PAPER_BG: &str = "#ffffff";
pub const READING_PAPER_FG: &str = "#111111";

// Colour roles. Every colour is a theme colour or a GTK colour function of
// one; no literal colour appears anywhere in the generated stylesheet.
pub const BG: &str = "@window_bg_color";
pub const FG: &str = "@window_fg_color";
pub const OUTLINE: &str = "@accent_color";
pub const RAISED: &str = "@card_bg_color";
pub const RAISED_FG: &str = "@card_fg_color";
pub const RECESSED: &str = "shade(@window_bg_color, 0.8)";
pub const SELECTED: &str = "mix(shade(@window_bg_color, 0.8), @accent_color, 0.5)";
pub const SELECTED_ACTIVE: &str = "mix(@card_bg_color, @accent_color, 0.5)";
pub const FOCUS_RING: &str = "@accent_color";
pub const HOVER: &str = "alpha(@window_fg_color, 0.1)";
pub const ACTIVE: &str = "alpha(@window_fg_color, 0.2)";
pub const HOVER_STRONG: &str = "alpha(@window_fg_color, 0.15)";
pub const SELECTION: &str = "alpha(@accent_color, 0.35)";
pub const PLACEHOLDER: &str = "alpha(@window_fg_color, 0.5)";
pub const RULE: &str = "alpha(@window_fg_color, 0.3)";
pub const ERROR: &str = "@error_bg_color";

/// One token at the current scale, rounded to whole pixels. A non-zero token
/// never becomes zero, so a border never disappears.
pub fn scaled(token: f64, scale: f64) -> i32 {
    let value = (token * scale).round() as i32;
    if token > 0.0 { value.max(1) } else { value }
}

/// One `TEXT_*` token's final pixel size: token × scale × `ui_text_size`.
/// `TEXT_EDITOR` never goes through this function; the editor keeps its own
/// `editor_zoom`.
pub fn ui_text_px(token: f64, scale: f64, ui_text_size: f64) -> i32 {
    scaled(token * ui_text_size, scale)
}

/// The CSS pill minimum, including both borders.
pub fn pill_height(scale: f64, ui_text_size: f64) -> i32 {
    let border = 2 * scaled(LINE_MID, scale);
    row_height(
        (scaled(CONTROL_H, scale) - border).max(1),
        ui_text_px(TEXT_CONTROL, scale, ui_text_size),
    ) + border
}

/// A pane's title bar: one `TEXT_ROW` line with `GAP_S / 2` above and below,
/// grown with the interface text like [`row_height`]. The ✕ uses the smaller
/// `ICON_PANE_CLOSE`, so at 100 % the bar is
/// `max(text line, 20) + 2 × 4 = 36 px`, down from M2c3's 44 px.
pub fn tile_bar_height(scale: f64, ui_text_size: f64) -> i32 {
    let padding = 2 * (scaled(GAP_S, scale) / 2).max(1);
    let close = scaled(ICON_PANE_CLOSE, scale);
    let text = ui_text_px(TEXT_ROW, scale, ui_text_size);
    // The bar's label is allocated by Pango at 1.40 em, one pixel more than
    // `text_line`'s 1.35 em minimum; using the allocated line keeps the bar's
    // logged height equal to the height GTK gives it.
    let line = ((f64::from(text) * 1.40).ceil() as i32)
        .max(text)
        .max(close);
    line + padding
}

/// The height a line of `text_px` needs, including ascenders and descenders.
/// Pango's line box is font-dependent; 1.35 em is a safe fit for the desktop's
/// sans family and is only ever used as a minimum, so a taller face grows
/// naturally.
pub fn text_line(text_px: i32) -> i32 {
    ((f64::from(text_px) * 1.35).ceil() as i32).max(text_px)
}

/// A row, pill or button's minimum height: its design height at this scale,
/// or one line of its grown text, whichever is taller.
pub fn row_height(design_px: i32, text_px: i32) -> i32 {
    design_px.max(text_line(text_px))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_tokens_keep_a_visible_pixel() {
        assert_eq!(scaled(GAP_L, 0.5), 12);
        assert_eq!(scaled(LINE_HAIR, 0.5), 1);
        assert_eq!(scaled(GAP_2XL, 1.0), 40);
        assert_eq!(scaled(0.0, 1.0), 0);
    }

    #[test]
    fn ui_text_is_token_times_scale_times_its_own_size() {
        assert_eq!(ui_text_px(TEXT_ROW, 1.0, 1.0), 20);
        assert_eq!(ui_text_px(TEXT_ROW, 1.0, 2.0), 40);
        assert_eq!(ui_text_px(TEXT_ROW, 2.0, 1.0), 40);
        assert_eq!(ui_text_px(TEXT_ROW, 0.5, 0.75), 8);
        // The editor's token is not part of the UI multiplier's arithmetic.
        assert_eq!(ui_text_px(TEXT_EDITOR, 1.0, 2.0), 32);
        assert_eq!(text_line(20), 27);
        assert_eq!(row_height(32, 20), 32);
        assert_eq!(row_height(32, 40), 54);
        assert!(row_height(32, 40) > 40, "descenders must not be cut off");
    }

    #[test]
    fn the_tile_bar_is_a_text_row_plus_half_a_gap_and_never_a_tall_pill() {
        // 20 px text is allocated a 28 px line; the 20 px close control does
        // not exceed it, so the bar is 28 px plus 4 px above and below.
        // M2c3's 44 px bar is gone; the header pill is still much taller.
        assert_eq!(tile_bar_height(1.0, 1.0), 36);
        assert!(tile_bar_height(1.0, 1.0) < pill_height(1.0, 1.0));
        assert_eq!(tile_bar_height(1.0, 2.0), 64);
        assert_eq!(tile_bar_height(1.0, 0.75), 29);
        assert_eq!(tile_bar_height(2.0, 1.0), 72);
        assert_eq!(tile_bar_height(0.5, 1.0), 18);
    }

    #[test]
    fn the_kept_tokens_have_their_gimbal_files_values() {
        let shared = [
            (GAP_S, 8.0),
            (GAP_M, 16.0),
            (GAP_L, 24.0),
            (GAP_XL, 32.0),
            (GAP_2XL, 40.0),
            (CONTROL_H, 50.0),
            (HEADER_H, 96.0),
            (HEADER_INSET, 24.0),
            (LINE_THIN, 2.0),
            (LINE_MID, 3.0),
            (RADIUS, 12.0),
            (RADIUS_PILL, 999.0),
            (TEXT_TITLE, 32.0),
            (TEXT_CONTROL, 24.0),
            (TEXT_ROW, 20.0),
            (TEXT_ITEM, 22.0),
            (DIR_ROW_H, 32.0),
            (SIDEBAR_W, 348.0),
            (SIDEBAR_MIN, 300.0),
            (ICON_TAB_CLOSE, 28.0),
            (ICON_PANE_CLOSE, 20.0),
            (ICON_PIN, 24.0),
            (PILL_W, 270.0),
            (ICON_NAV, 32.0),
            (ICON_HEADER_SMALL, 24.0),
        ];
        for (value, expected) in shared {
            assert_eq!(value, expected);
        }
        assert_eq!((DEFAULT_W, DEFAULT_H), (2560, 1440));
        assert!(scaled(ICON_HEADER_SMALL, 1.0) < scaled(ICON_NAV, 1.0));
    }
}
