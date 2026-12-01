// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/css.rs
//! The one generated stylesheet.
//!
//! The header, pills, window buttons and menus are ported from Gimbal Files.
//! File-manager-only rules (drive bars, grid and list cells, the sidebar,
//! previews, the Trash browser, search results) were removed in M1a. M1b adds
//! the editor's rules; nothing else builds CSS.
//!
//! Rules 1 and 2 of the look spec hold here: no colour literal and no font
//! family, except the config's own UI-font override. Every size is a design
//! token times the scale setting.
#![allow(dead_code)]

use crate::look::icons::FLOAT_PALETTE;
use crate::look::motion;
use crate::look::tokens::*;

/// One rule per line, so the stylesheet can be read and diffed live.
pub fn css(scale: f64, font: Option<&str>, opacity: f64) -> String {
    css_impl(scale, font, None, opacity, 1.0, false)
}

/// The shared stylesheet with the desktop's monospace family. `None` falls
/// back to the generic `monospace` family, never a hard-coded face.
pub fn css_with_mono(
    scale: f64,
    font: Option<&str>,
    mono: Option<&str>,
    opacity: f64,
    editor_zoom: f64,
) -> String {
    css_impl(scale, font, mono, opacity, editor_zoom, true)
}

fn css_impl(
    scale: f64,
    font: Option<&str>,
    mono: Option<&str>,
    opacity: f64,
    editor_zoom: f64,
    use_mono: bool,
) -> String {
    let p = |token: f64| scaled(token, scale);
    let font = font
        .map(|family| format!("font-family: \"{}\";", family.replace(['"', '\\', ';'], "")))
        .unwrap_or_default();
    let mono = if use_mono {
        mono.map(|family| format!("\"{}\"", family.replace(['"', '\\', ';'], "")))
            .unwrap_or_else(|| "monospace".to_string())
    } else {
        String::new()
    };
    // The config allows 0.50–1.00. Do not clamp to a narrower range: a very
    // low value is a very see-through window, by the config's choice.
    let o = opacity.clamp(0.0, 1.0);
    let fill = |role: &str| format!("alpha({role}, {o:.2})");
    let (gs, gm, gl, gxl) = (p(GAP_S), p(GAP_M), p(GAP_L), p(GAP_XL));
    let (ch, hh, inset) = (p(CONTROL_H), p(HEADER_H), p(HEADER_INSET));
    let (hair, thin, mid) = (p(LINE_HAIR), p(LINE_THIN), p(LINE_MID));
    let (r, rp, ri) = (p(RADIUS), p(RADIUS_PILL), p(RADIUS_ICON));
    let (tt, tc, trow, tmono, tsmall) = (
        p(TEXT_TITLE),
        p(TEXT_CONTROL),
        p(TEXT_ROW),
        p(TEXT_MONO_ISH),
        p(TEXT_SMALL),
    );
    let (itc, inav, ismall) = (p(ICON_TAB_CLOSE), p(ICON_NAV), p(ICON_HEADER_SMALL));
    let (dirrow, titem, ipin) = (p(DIR_ROW_H), p(TEXT_ITEM), p(ICON_PIN));
    let irow = p(ICON_NAV);
    let editor_size = scaled(TEXT_EDITOR * editor_zoom, scale);
    let dot = p(GAP_S);
    let status_h = p(STATUS_H);
    let pill_h = (p(CONTROL_H) - 2 * mid).max(1);
    let pill_w = (p(PILL_W) - 2 * gm - 2 * mid).max(1);
    let close_inner = (itc - 2 * thin).max(1);
    let pitch = p(PILL_W) + p(GAP_L);
    let hover_ms = motion::ms(120);
    let slide_ms = motion::ms(150);
    let window_bg = fill(BG);
    let pill_bg = fill(RECESSED);
    let pill_active = fill(RAISED);
    let pill_selected = fill(SELECTED);
    let pill_selected_active = fill(SELECTED_ACTIVE);
    format!(
        "\
window.gimbal-look, window.gimbal-look.background {{ background-color: {window_bg}; color: {FG}; font-size: {tc}px; {font} }}
.gl-header {{ min-height: {hh}px; padding: 0 {inset}px; }}
.gl-header-spacer {{ min-width: 0; }}
.gl-icon-button {{ all: unset; color: {FG}; padding: {gs}px; min-width: {inav}px; min-height: {inav}px; border-radius: {r}px; -gtk-icon-size: {inav}px; }}
.gl-icon-button:hover {{ background-color: {HOVER}; }}
.gl-icon-button:active {{ background-color: {ACTIVE}; }}
.gl-icon-button:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-icon-button:disabled {{ color: alpha({FG}, 0.45); }}
.gl-icon-button:disabled:hover, .gl-icon-button:disabled:active {{ background-color: transparent; }}
.gl-icon-button.nav {{ padding: 0 {gs}px; min-width: {inav}px; min-height: {ch}px; border-radius: {ri}px; -gtk-icon-size: {inav}px; margin-right: {gl}px; }}
.gl-icon-button.winbtn {{ padding: 0 {gs}px; min-width: {ismall}px; min-height: {ismall}px; border-radius: {ri}px; -gtk-icon-size: {ismall}px; margin-left: {gl}px; }}
.gl-icon-button.winbtn.left {{ margin-left: 0; margin-right: {gl}px; }}
.gl-icon-button.float {{ -gtk-icon-palette: {float_palette}; }}
.gl-icon-button.float image {{ -gtk-icon-size: {ismall}px; }}
.gl-icon-button.maximize image {{ -gtk-icon-size: {ismall}px; }}
.gl-icon-button.close image {{ -gtk-icon-size: {ismall}px; }}
.gl-strip {{ margin-right: 0; }}
.gl-pill {{ all: unset; min-height: {pill_h}px; padding: 0 {gm}px; border: {mid}px solid {OUTLINE}; border-radius: {rp}px; background-color: {pill_bg}; color: {FG}; transition: background-color {hover_ms}ms; }}
.gl-pill.tab {{ min-width: {pill_w}px; margin-bottom: {gs}px; }}
.gl-pill.active {{ background-color: {pill_active}; color: {RAISED_FG}; }}
.gl-pill.selected {{ background-color: {pill_selected}; }}
.gl-pill.active.selected {{ background-color: {pill_selected_active}; }}
.gl-pill label {{ font-size: {tc}px; }}
.gl-pill-close {{ all: unset; min-width: {close_inner}px; min-height: {close_inner}px; padding: 0; -gtk-icon-size: {close_inner}px; border: {thin}px solid {FG}; border-radius: {rp}px; color: {FG}; margin-left: {gm}px; }}
.gl-pill-close:hover {{ background-color: {HOVER_STRONG}; }}
.gl-pill-close:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-pill.active .gl-pill-close {{ color: {RAISED_FG}; border-color: {RAISED_FG}; }}
.gl-pill-wrap {{ transition: transform {slide_ms}ms; }}
.gl-pill-wrap.slide-left {{ transform: translateX(-{pitch}px); }}
.gl-pill-wrap.slide-right {{ transform: translateX({pitch}px); }}
.gl-menu {{ padding: {gs}px; }}
.gl-menu-item {{ all: unset; min-height: {ch}px; padding: {gs}px {gm}px; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-menu-item:hover {{ background-color: {HOVER}; }}
/* A heading borrows the row's size and padding but isn't clickable, so it
   never lights up (Kyle, Nov 30). */
label.gl-menu-item:hover {{ background-color: transparent; }}
.gl-menu-item:disabled {{ color: alpha({FG}, 0.45); }}
.gl-menu-item:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-menu-accelerator {{ color: alpha({FG}, 0.6); font-size: {tsmall}px; margin-left: {gxl}px; }}
.gl-menu-note {{ padding: {gs}px {gm}px; color: alpha({FG}, 0.75); font-size: {tsmall}px; }}
.gl-title {{ font-size: {tt}px; color: {FG}; }}
.gl-rule {{ min-height: {hair}px; background-color: {RULE}; }}
.gl-mono, .gl-text {{ {mono_family} }}
.gl-text {{ font-size: {tmono}px; }}
.gl-editor {{ {mono_prefix}font-size: {editor_size}px; }}
window.gimbal-look .gl-editor, window.gimbal-look .gl-editor > text, window.gimbal-look .gl-editor > border.left, window.gimbal-look .gl-editor > border.right, window.gimbal-look .gl-editor > border.left > gutter, window.gimbal-look .gl-editor > border.right > gutter, window.gimbal-look .gl-editor-scroll, window.gimbal-look .gl-editor-scroll > viewport {{ background-color: transparent; }}
.gl-newtab {{ padding: 0 {gs}px; min-width: {ismall}px; min-height: {ch}px; border-radius: {ri}px; -gtk-icon-size: {ismall}px; margin-left: {gs}px; margin-right: {gs}px; }}
.gl-tab-dot {{ min-width: {dot}px; min-height: {dot}px; border-radius: {rp}px; background-color: {OUTLINE}; margin-right: {gs}px; }}
.gl-tab-shield {{ -gtk-icon-size: {trow}px; color: {FG}; margin-right: {gs}px; }}
.gl-pill.accordion:hover {{ background-color: {pill_selected}; }}
.gl-field {{ min-height: {pill_h}px; padding: 0 {gm}px; border: {mid}px solid {OUTLINE}; border-radius: {r}px; color: {FG}; }}
.gl-field:focus-within {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-field .gl-icon-button {{ padding: 0; min-width: {ismall}px; min-height: {ismall}px; border-radius: {ri}px; -gtk-icon-size: {ismall}px; }}
.gl-field label {{ font-size: {tc}px; }}
.gl-field entry {{ all: unset; padding: 0; background-color: transparent; color: {FG}; caret-color: {FG}; font-size: {tc}px; }}
.gl-field entry > text > selection {{ background-color: {SELECTION}; color: {BG}; }}
.gl-field entry > text > placeholder {{ color: {PLACEHOLDER}; }}
.gl-search {{ padding: {gs}px {gm}px; }}
.gl-search-error {{ color: {ERROR}; }}
.gl-field-toggle {{ all: unset; min-width: {pill_h}px; min-height: {pill_h}px; border-radius: {ri}px; color: {FG}; font-size: {tc}px; }}
.gl-field-toggle:hover {{ background-color: {HOVER}; }}
.gl-field-toggle:checked {{ background-color: {SELECTED}; }}
.gl-banner {{ padding: {gs}px {gm}px; background-color: alpha(@accent_color, 0.18); border-bottom: {hair}px solid {RULE}; }}
.gl-banner label {{ color: {FG}; font-size: {trow}px; }}
.gl-banner-button {{ all: unset; min-height: {pill_h}px; padding: 0 {gm}px; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-banner-button:hover {{ background-color: {HOVER}; }}
.gl-banner-button:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-status {{ min-height: {status_h}px; padding: 0 {gm}px; }}
.gl-status label {{ color: alpha({FG}, 0.75); font-size: {tsmall}px; }}
.gl-status-bar {{ color: {FG}; }}
.gl-menu-scroll, .gl-menu-scroll > viewport {{ background-color: transparent; }}
.gl-icon-slot {{ min-width: {irow}px; min-height: {irow}px; padding: {gs}px; }}
.gl-panel {{ border: {mid}px solid {OUTLINE}; border-radius: {r}px; padding: {gm}px; }}
.gl-panel.gl-anim {{ border-color: transparent; }}
.gl-panel-outline {{ all: unset; border: {mid}px solid {OUTLINE}; border-radius: {r}px; }}
.gl-tree, .gl-tree listview, .gl-tree listview > row, .gl-tree scrolledwindow, .gl-tree viewport {{ background-color: transparent; }}
.gl-tree listview > row {{ min-height: {dirrow}px; border-radius: {ri}px; }}
.gl-tree listview > row:selected {{ background-color: alpha(@accent_bg_color, 0.45); }}
.gl-tree listview > row:hover {{ background-color: {HOVER}; }}
.gl-tree-row {{ min-height: {dirrow}px; padding: 0 {gs}px; }}
.gl-tree-row label {{ font-size: {titem}px; color: {FG}; }}
.gl-tree-row image {{ -gtk-icon-size: {ipin}px; color: {FG}; }}
.gl-tree-row.dim label, .gl-tree-row.dim image {{ color: alpha({FG}, 0.55); }}
.gl-tree-expander {{ all: unset; min-width: {tsmall}px; min-height: {tsmall}px; -gtk-icon-size: {tsmall}px; color: alpha({FG}, 0.75); border-radius: {ri}px; }}
.gl-tree-expander:hover {{ background-color: {HOVER}; }}
.gl-tree-empty {{ padding: {gm}px; font-size: {trow}px; color: alpha({FG}, 0.75); }}
.gl-sidebar-open {{ all: unset; min-height: {pill_h}px; padding: 0 {gm}px; border: {thin}px solid {OUTLINE}; border-radius: {rp}px; color: {FG}; font-size: {trow}px; }}
.gl-sidebar-open:hover {{ background-color: {HOVER}; }}
.gl-sidebar-open:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}",
        float_palette = FLOAT_PALETTE,
        mono_family = if use_mono {
            format!("font-family: {mono};")
        } else {
            String::new()
        },
        mono_prefix = if use_mono {
            format!("font-family: {mono}; ")
        } else {
            String::new()
        },
    )
}

/// Where the tab strip stretches and when the pills must collapse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub fits: bool,
    pub strip_width: i32,
}

/// The outer width of one header window-control button: the small glyph, the
/// horizontal padding and the margin `.gl-icon-button.winbtn` gives it.
pub fn window_button_width(scale: f64) -> i32 {
    scaled(ICON_HEADER_SMALL, scale) + 2 * scaled(GAP_S, scale) + scaled(GAP_L, scale)
}

/// The outer width of a nav button (the ☰ menu): the glyph, its horizontal
/// padding and the right margin `.gl-icon-button.nav` gives it.
pub fn nav_button_width(scale: f64) -> i32 {
    scaled(ICON_NAV, scale) + 2 * scaled(GAP_S, scale) + scaled(GAP_L, scale)
}

/// The outer width of the new-tab button after the strip: the small glyph,
/// its horizontal padding and its two `gap-s` margins.
pub fn new_tab_width(scale: f64) -> i32 {
    scaled(ICON_HEADER_SMALL, scale) + 4 * scaled(GAP_S, scale)
}

/// M1a's fit rule: the ☰ button, the strip and the window buttons against the
/// header's width. The floating pill list when they don't fit is M1b's
/// `overflow` behaviour.
pub fn header_fits(available: i32, pills: usize, window_buttons: usize, scale: f64) -> Fit {
    let p = |token: f64| scaled(token, scale);
    let strip_width = if pills == 0 {
        0
    } else {
        pills as i32 * p(PILL_W) + (pills as i32 - 1) * p(GAP_L)
    };
    let fixed = 2 * p(HEADER_INSET)
        + nav_button_width(scale)
        + window_buttons as i32 * window_button_width(scale)
        + p(GAP_XL);
    Fit {
        fits: available - fixed >= strip_width,
        strip_width,
    }
}

/// Where a dragged pill lands and how far every other pill slides.
#[derive(Clone, Debug, PartialEq)]
pub struct DragLayout {
    pub to: usize,
    pub offset: f64,
    pub slides: Vec<f64>,
}

pub fn drag_layout(from: usize, dx: f64, pitch: f64, count: usize) -> DragLayout {
    if count == 0 || from >= count || pitch <= 0.0 {
        return DragLayout {
            to: from,
            offset: 0.0,
            slides: Vec::new(),
        };
    }
    let left = from as f64 * pitch;
    let offset = dx.clamp(-left, (count - 1) as f64 * pitch - left);
    let to = (from as f64 + (offset / pitch).round()).clamp(0.0, (count - 1) as f64) as usize;
    let slide = if to > from {
        -pitch
    } else if to < from {
        pitch
    } else {
        0.0
    };
    let slides = (0..count)
        .map(|index| {
            let crossed = (from < index && index <= to) || (to <= index && index < from);
            if crossed { slide } else { 0.0 }
        })
        .collect();
    DragLayout { to, offset, slides }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: f64 = 0.85;

    #[test]
    fn spec_rules() {
        let plain = css(1.0, None, PLAIN);
        for bad in [
            "#", "rgb(", "hsl(", "red", "white", "black", "gray", "green",
        ] {
            assert!(!plain.contains(bad), "colour literal {bad:?}");
        }
        assert!(!plain.contains("font-family"));
        assert!(css(1.0, Some("Fira Sans"), PLAIN).contains("font-family: \"Fira Sans\";"));
        assert!(plain.contains("alpha(@window_bg_color, 0.85)"));
        assert!(!plain.contains(".gl-panel { background-color"));
    }

    #[test]
    fn every_rule_stays_one_per_line() {
        for line in css(1.0, None, PLAIN).lines() {
            assert!(
                line.matches('{').count() <= 1,
                "two rules on one line: {line}"
            );
        }
    }

    #[test]
    fn the_pill_is_the_gimbal_shape() {
        let plain = css(1.0, None, PLAIN);
        for rule in [
            ".gl-pill { all: unset; min-height: 44px; padding: 0 16px; border: 3px solid @accent_color; border-radius: 999px;",
            ".gl-pill.tab { min-width: 232px; margin-bottom: 8px; }",
            ".gl-pill.active { background-color: alpha(@card_bg_color, 0.85); color: @card_fg_color; }",
            ".gl-pill-close { all: unset; min-width: 24px; min-height: 24px; padding: 0; -gtk-icon-size: 24px;",
            ".gl-pill.active .gl-pill-close { color: @card_fg_color; border-color: @card_fg_color; }",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        let half = css(0.5, None, PLAIN);
        assert!(half.contains(
            ".gl-pill { all: unset; min-height: 21px; padding: 0 8px; border: 2px solid @accent_color;"
        ));
        assert!(half.contains(".gl-pill-close { all: unset; min-width: 12px; min-height: 12px;"));
    }

    #[test]
    fn menu_headings_do_not_light_up_like_rows() {
        let plain = css(1.0, None, PLAIN);
        let row = plain
            .find(".gl-menu-item:hover { background-color:")
            .expect("the row hover");
        let heading = plain
            .find("label.gl-menu-item:hover { background-color: transparent; }")
            .expect("the heading rule");
        assert!(
            heading > row,
            "the heading rule must come after the row hover"
        );
    }

    #[test]
    fn the_monospace_family_comes_from_the_shared_look() {
        let mono = css_with_mono(1.0, None, Some("Fira Code"), PLAIN, 1.0);
        assert!(mono.contains(".gl-mono, .gl-text { font-family: \"Fira Code\"; }"));
        assert!(mono.contains(".gl-editor { font-family: \"Fira Code\"; font-size: 16px; }"));
        assert!(mono.contains(".gl-text { font-size: 16px; }"));
        assert!(!css(1.0, None, PLAIN).contains("font-family"));
        assert!(css_with_mono(1.0, None, None, PLAIN, 1.0).contains("font-family: monospace;"));
    }

    #[test]
    fn the_editor_is_see_through_and_scales_with_the_text_zoom() {
        let plain = css(1.0, None, PLAIN);
        for rule in [
            "window.gimbal-look .gl-editor, window.gimbal-look .gl-editor > text, window.gimbal-look .gl-editor > border.left, window.gimbal-look .gl-editor > border.right, window.gimbal-look .gl-editor > border.left > gutter, window.gimbal-look .gl-editor > border.right > gutter, window.gimbal-look .gl-editor-scroll, window.gimbal-look .gl-editor-scroll > viewport { background-color: transparent; }",
            ".gl-editor { font-size: 16px; }",
            ".gl-tab-dot { min-width: 8px; min-height: 8px; border-radius: 999px; background-color: @accent_color;",
            ".gl-status { min-height: 40px; padding: 0 16px; }",
            ".gl-newtab { padding: 0 8px; min-width: 24px; min-height: 50px;",
            ".gl-pill.accordion:hover { background-color: alpha(mix(shade(@window_bg_color, 0.8), @accent_color, 0.5), 0.85); }",
            ".gl-field { min-height: 44px; padding: 0 16px; border: 3px solid @accent_color; border-radius: 12px; color: @window_fg_color; }",
            ".gl-field entry { all: unset; padding: 0; background-color: transparent; color: @window_fg_color; caret-color: @window_fg_color; font-size: 24px; }",
            ".gl-banner { padding: 8px 16px; background-color: alpha(@accent_color, 0.18);",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        let half = css(0.5, None, PLAIN);
        assert!(half.contains(
            ".gl-field { min-height: 21px; padding: 0 8px; border: 2px solid @accent_color;"
        ));
        let zoomed = css_with_mono(1.0, None, Some("Iosevka"), PLAIN, 1.5);
        assert!(zoomed.contains(".gl-editor { font-family: \"Iosevka\"; font-size: 24px; }"));
        let half = css_with_mono(0.5, None, Some("Iosevka"), PLAIN, 1.0);
        assert!(half.contains(".gl-editor { font-family: \"Iosevka\"; font-size: 8px; }"));
    }

    #[test]
    fn opacity_follows_the_config_range() {
        assert!(css(1.0, None, 0.5).contains("alpha(@window_bg_color, 0.50)"));
        assert!(css(1.0, None, 1.0).contains("alpha(@window_bg_color, 1.00)"));
        assert!(css(1.0, None, 1.5).contains("alpha(@window_bg_color, 1.00)"));
    }

    #[test]
    fn the_window_buttons_agree_with_the_fit_maths() {
        // One drawn button: a 24 px glyph, 8 px padding either side and a
        // 24 px margin.
        assert_eq!(window_button_width(1.0), 64);
        assert_eq!(window_button_width(0.5), 32);
        assert_eq!(nav_button_width(1.0), 72);
        assert_eq!(nav_button_width(0.5), 36);
        assert_eq!(new_tab_width(1.0), 56);
        assert_eq!(new_tab_width(0.5), 28);
        let plain = css(1.0, None, PLAIN);
        for rule in [
            ".gl-icon-button.winbtn { padding: 0 8px; min-width: 24px; min-height: 24px;",
            ".gl-icon-button.close image { -gtk-icon-size: 24px; }",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        let half = css(0.5, None, PLAIN);
        assert!(half.contains(
            ".gl-icon-button.winbtn { padding: 0 4px; min-width: 12px; min-height: 12px;"
        ));
    }

    #[test]
    fn header_fits_counts_both_the_menu_and_the_window_buttons() {
        let one = header_fits(2560, 1, 3, 1.0);
        assert!(one.fits);
        assert_eq!(one.strip_width, 270);
        let fixed = 2 * scaled(HEADER_INSET, 1.0)
            + nav_button_width(1.0)
            + 3 * window_button_width(1.0)
            + scaled(GAP_XL, 1.0);
        assert_eq!(fixed, 48 + 72 + 192 + 32);
        // The last width that still fits one pill is exactly the fixed part
        // plus the pill.
        assert!(header_fits(fixed + 270, 1, 3, 1.0).fits);
        assert!(!header_fits(fixed + 269, 1, 3, 1.0).fits);
        // Each extra pill costs its width and one gap.
        assert_eq!(header_fits(2560, 3, 3, 1.0).strip_width, 3 * 270 + 2 * 24);
        // Half scale halves all of it.
        let half = header_fits(800, 1, 3, 0.5);
        assert!(half.fits, "{half:?}");
        assert_eq!(half.strip_width, 135);
    }

    #[test]
    fn drag_arithmetic() {
        let pitch = 294.0;
        let right = drag_layout(1, 1.2 * pitch, pitch, 4);
        assert_eq!((right.to, right.offset), (2, 1.2 * pitch));
        assert_eq!(right.slides, [0.0, 0.0, -pitch, 0.0]);
        let left = drag_layout(2, -0.6 * pitch, pitch, 4);
        assert_eq!(left.to, 1);
        assert_eq!(left.slides, [0.0, pitch, 0.0, 0.0]);
        let still = drag_layout(1, 0.49 * pitch, pitch, 4);
        assert_eq!((still.to, still.slides.clone()), (1, vec![0.0; 4]));
        assert_eq!(drag_layout(4, 100.0, pitch, 4).to, 4);
        assert!(drag_layout(0, 100.0, 0.0, 4).slides.is_empty());
    }
}
