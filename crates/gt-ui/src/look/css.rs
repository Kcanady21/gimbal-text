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
    css_impl(scale, font, None, opacity, 1.0, 1.0, false)
}

/// The shared stylesheet with the desktop's monospace family. `None` falls
/// back to the generic `monospace` family, never a hard-coded face.
pub fn css_with_mono(
    scale: f64,
    font: Option<&str>,
    mono: Option<&str>,
    opacity: f64,
    editor_zoom: f64,
    ui_text_size: f64,
) -> String {
    css_impl(scale, font, mono, opacity, editor_zoom, ui_text_size, true)
}

fn css_impl(
    scale: f64,
    font: Option<&str>,
    mono: Option<&str>,
    opacity: f64,
    editor_zoom: f64,
    ui_text_size: f64,
    use_mono: bool,
) -> String {
    let p = |token: f64| scaled(token, scale);
    let t = |token: f64| ui_text_px(token, scale, ui_text_size);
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
    // The focus ring sits half a gap outside the tile's border (look spec:
    // `gap-s / 2`), so the tile's fill stays clean and the ring reads at the
    // full accent strength.
    let gs2 = (gs / 2).max(1);
    let (ch, hh, inset) = (p(CONTROL_H), p(HEADER_H), p(HEADER_INSET));
    let (hair, thin, mid) = (p(LINE_HAIR), p(LINE_THIN), p(LINE_MID));
    let (r, rp, ri) = (p(RADIUS), p(RADIUS_PILL), p(RADIUS_ICON));
    let (tt, tc, trow, tmono, tsmall) = (
        t(TEXT_TITLE),
        t(TEXT_CONTROL),
        t(TEXT_ROW),
        t(TEXT_MONO_ISH),
        t(TEXT_SMALL),
    );
    let (itc, inav, ismall) = (p(ICON_TAB_CLOSE), p(ICON_NAV), p(ICON_HEADER_SMALL));
    let (dirrow, titem, ipin) = (
        row_height(p(DIR_ROW_H), t(TEXT_ITEM)),
        t(TEXT_ITEM),
        p(ICON_PIN),
    );
    let irow = p(ICON_NAV);
    let trow_icon = p(TEXT_ROW);
    let small_icon = p(TEXT_SMALL);
    let editor_size = scaled(TEXT_EDITOR * editor_zoom, scale);
    let dot = p(GAP_S);
    let status_h = row_height(p(STATUS_H), tsmall);
    let pill_h = pill_height(scale, ui_text_size) - 2 * mid;
    let bar_h = tile_bar_height(scale, ui_text_size);
    let bar_pad = (gs / 2).max(1);
    let bar_inner = (bar_h - 2 * bar_pad).max(1);
    let pane_close = p(ICON_PANE_CLOSE);
    let pane_close_inner = (pane_close - 2 * thin).max(1);
    let field_h = row_height(pill_h, tc);
    let menu_h = row_height(ch, trow);
    let banner_h = row_height(pill_h, trow);
    let small_h = row_height(p(TEXT_SMALL), tsmall);
    let toggle_h = row_height(ismall, tsmall);
    let pill_outer = tab_pill_width(scale, ui_text_size);
    let pill_w = (pill_outer - 2 * gm - 2 * mid).max(1);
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
.gl-icon-button.render {{ padding: 0 {gs}px; min-width: {ismall}px; min-height: {ch}px; border-radius: {ri}px; -gtk-icon-size: {ismall}px; margin-left: {gs}px; }}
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
.gl-tile {{ background-color: {RAISED}; border: {thin}px solid {OUTLINE}; border-radius: {r}px; color: {FG}; }}
.gl-tile.focused {{ outline: {thin}px solid {FOCUS_RING}; outline-offset: {gs2}px; }}
.gl-tile-bar {{ min-height: {bar_inner}px; padding: {bar_pad}px {gm}px; border-radius: {r}px {r}px 0 0; background-color: transparent; color: {FG}; }}
.gl-tile-bar label {{ font-size: {trow}px; }}
.gl-tile.focused .gl-tile-bar {{ background-color: alpha(@accent_bg_color, 0.35); color: {FG}; }}
.gl-tile-close {{ all: unset; min-width: {pane_close_inner}px; min-height: {pane_close_inner}px; padding: 0; -gtk-icon-size: {pane_close_inner}px; border: {thin}px solid {FG}; border-radius: {rp}px; color: {FG}; margin-left: {gm}px; }}
.gl-tile-close:hover {{ background-color: {HOVER_STRONG}; }}
.gl-tile-action {{ all: unset; min-width: {pane_close_inner}px; min-height: {pane_close_inner}px; padding: {thin}px; -gtk-icon-size: {pane_close_inner}px; border-radius: {rp}px; color: {FG}; }}
.gl-tile-action:hover {{ background-color: {HOVER_STRONG}; }}
.gl-tile-action:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-tile-close:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-tile-bar-rule {{ min-height: {thin}px; background-color: {OUTLINE}; }}
/* At a 0 px gap the panes' borders touch. The trailing edge gives up its
   border, and both sides square the meeting corners, so one line remains. */
.gl-tile.join-right {{ border-right-width: 0; border-top-right-radius: 0; border-bottom-right-radius: 0; }}
.gl-tile.join-bottom {{ border-bottom-width: 0; border-bottom-left-radius: 0; border-bottom-right-radius: 0; }}
.gl-tile.join-left {{ border-top-left-radius: 0; border-bottom-left-radius: 0; }}
.gl-tile.join-top {{ border-top-left-radius: 0; border-top-right-radius: 0; }}
.gl-split-scroll, .gl-split-scroll > viewport {{ background-color: transparent; }}
.gl-split-drop-line {{ background-color: {OUTLINE}; }}
.gl-split-add {{ background-color: {pill_bg}; border: {thin}px solid {OUTLINE}; }}
.gl-menu {{ padding: {gs}px; }}
.gl-menu-item {{ all: unset; min-height: {menu_h}px; padding: {gs}px {gm}px; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-menu-item:hover {{ background-color: {HOVER}; }}
/* A heading borrows the row's size and padding but isn't clickable, so it
   never lights up (Kyle, Nov 30). */
label.gl-menu-item:hover {{ background-color: transparent; }}
.gl-menu-item:disabled {{ color: alpha({FG}, 0.45); }}
.gl-menu-item:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-menu-accelerator {{ color: alpha({FG}, 0.6); font-size: {tsmall}px; margin-left: {gxl}px; }}
.gl-menu-note {{ padding: {gs}px {gm}px; color: alpha({FG}, 0.75); font-size: {tsmall}px; }}
.gl-session-dialog {{ color: {FG}; }}
.gl-session-list {{ background-color: transparent; }}
.gl-session-row {{ border-radius: {r}px; }}
.gl-session-row:hover {{ background-color: {HOVER}; }}
.gl-session-row:selected {{ background-color: {SELECTED}; }}
.gl-session-name {{ color: {FG}; font-size: {trow}px; }}
.gl-session-meta {{ color: alpha({FG}, 0.7); font-size: {tsmall}px; }}
.gl-session-current {{ color: {FG}; font-size: {tsmall}px; padding: 0 {gs}px; border: {thin}px solid {OUTLINE}; border-radius: {rp}px; }}
.gl-session-buttons {{ margin-top: {gs}px; }}
.gl-session-button {{ all: unset; min-height: {banner_h}px; padding: 0 {gm}px; border: {thin}px solid {OUTLINE}; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-session-button:hover {{ background-color: {HOVER}; }}
.gl-session-button.suggested {{ background-color: {SELECTED}; }}
.gl-session-button:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
/* The Settings dialog and its Keyboard Shortcuts page (M2e). */
.gl-settings-dialog {{ color: {FG}; }}
.gl-settings-row {{ min-height: {menu_h}px; }}
.gl-settings-name {{ color: {FG}; font-size: {trow}px; }}
.gl-settings-dialog .gl-segments {{ margin-left: {gs}px; }}
.gl-shortcut-name {{ color: {FG}; font-size: {trow}px; }}
.gl-shortcut-chip {{ padding: 0 {gs}px; border-radius: {rp}px; background-color: {RECESSED}; }}
.gl-shortcut-chip .gl-shortcut-key {{ padding: {hair}px {gs2}px; border: {thin}px solid {OUTLINE}; border-radius: {r}px; }}
.gl-shortcut-warning {{ color: {ERROR}; font-size: {tsmall}px; }}
/* A compact −/value/+ row in the ☰ menu's View section. It borrows the menu
   row's start padding and vertical padding so its label lines up with every
   other row; the −/value/+ group sits at the right like a shortcut hint. */
.gl-size-row {{ min-height: {menu_h}px; padding: {gs}px {gm}px; }}
.gl-size-group {{ margin-left: {gxl}px; }}
.gl-size-name {{ color: {FG}; font-size: {trow}px; }}
.gl-size-button {{ all: unset; min-width: {menu_h}px; min-height: {menu_h}px; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-size-button:hover {{ background-color: {HOVER}; }}
.gl-size-button:active {{ background-color: {ACTIVE}; }}
.gl-size-button:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-size-value {{ all: unset; min-height: {menu_h}px; padding: 0 {gs}px; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-size-value:hover {{ background-color: {HOVER}; }}
.gl-size-value:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-opacity-row {{ min-height: {menu_h}px; padding: {gs}px {gm}px; }}
.gl-opacity-scale {{ min-height: {menu_h}px; }}
.gl-opacity-scale trough {{ min-height: {small_h}px; background-color: {RECESSED}; border-radius: {rp}px; }}
.gl-opacity-scale highlight {{ background-color: {OUTLINE}; border-radius: {rp}px; }}
.gl-opacity-scale slider {{ min-width: {small_h}px; min-height: {small_h}px; background-color: {OUTLINE}; border-radius: {rp}px; }}
.gl-opacity-scale value {{ color: {FG}; font-size: {trow}px; }}
.gl-title {{ font-size: {tt}px; color: {FG}; }}
.gl-rule {{ min-height: {hair}px; background-color: {RULE}; }}
.gl-mono, .gl-text {{ {mono_family} }}
.gl-text {{ font-size: {tmono}px; }}
.gl-editor {{ {mono_prefix}font-size: {editor_size}px; }}
window.gimbal-look .gl-editor, window.gimbal-look .gl-editor > text, window.gimbal-look .gl-editor > border.left, window.gimbal-look .gl-editor > border.right, window.gimbal-look .gl-editor > border.left > gutter, window.gimbal-look .gl-editor > border.right > gutter, window.gimbal-look .gl-editor-scroll, window.gimbal-look .gl-editor-scroll > viewport {{ background-color: transparent; }}
/* Reading colours own the editor's whole surface: its fixed background is
   the point, so it stays opaque whatever the window opacity is. */
window.gimbal-look .gl-editor.gl-reading-gray, window.gimbal-look .gl-editor.gl-reading-gray > text, window.gimbal-look .gl-editor.gl-reading-gray > border.left, window.gimbal-look .gl-editor.gl-reading-gray > border.right, window.gimbal-look .gl-editor.gl-reading-gray > border.left > gutter, window.gimbal-look .gl-editor.gl-reading-gray > border.right > gutter, window.gimbal-look .gl-editor-scroll.gl-reading-gray, window.gimbal-look .gl-editor-scroll.gl-reading-gray > viewport {{ background-color: {READING_GRAY_BG}; }}
window.gimbal-look .gl-editor.gl-reading-paper, window.gimbal-look .gl-editor.gl-reading-paper > text, window.gimbal-look .gl-editor.gl-reading-paper > border.left, window.gimbal-look .gl-editor.gl-reading-paper > border.right, window.gimbal-look .gl-editor.gl-reading-paper > border.left > gutter, window.gimbal-look .gl-editor.gl-reading-paper > border.right > gutter, window.gimbal-look .gl-editor-scroll.gl-reading-paper, window.gimbal-look .gl-editor-scroll.gl-reading-paper > viewport {{ background-color: {READING_PAPER_BG}; }}
.gl-newtab {{ padding: 0 {gs}px; min-width: {ismall}px; min-height: {ch}px; border-radius: {ri}px; -gtk-icon-size: {ismall}px; margin-left: {gs}px; margin-right: {gs}px; }}
.gl-tab-dot {{ min-width: {dot}px; min-height: {dot}px; border-radius: {rp}px; background-color: {OUTLINE}; margin-right: {gs}px; }}
.gl-tab-shield {{ -gtk-icon-size: {trow_icon}px; color: {FG}; margin-right: {gs}px; }}
.gl-pill.accordion:hover {{ background-color: {pill_selected}; }}
.gl-field {{ min-height: {field_h}px; padding: 0 {gm}px; border: {mid}px solid {OUTLINE}; border-radius: {r}px; color: {FG}; }}
.gl-field:focus-within {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-field .gl-icon-button {{ padding: 0; min-width: {ismall}px; min-height: {ismall}px; border-radius: {ri}px; -gtk-icon-size: {ismall}px; }}
.gl-field label {{ font-size: {tc}px; }}
.gl-field entry {{ all: unset; padding: 0; background-color: transparent; color: {FG}; caret-color: {FG}; font-size: {tc}px; }}
.gl-field entry > text > selection {{ background-color: {SELECTION}; color: {BG}; }}
.gl-field entry > text > placeholder {{ color: {PLACEHOLDER}; }}
.gl-search {{ padding: {gs}px {gm}px; }}
.gl-search-entry {{ margin-right: {gs}px; }}
.gl-search-expander {{ all: unset; min-width: {ismall}px; min-height: {ismall}px; border-radius: {ri}px; color: {FG}; -gtk-icon-size: {ismall}px; margin-right: {gs}px; }}
.gl-search-expander:hover {{ background-color: {HOVER}; }}
.gl-search-expander:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-search-replace {{ margin-top: {gs}px; }}
.gl-search-replace-all {{ all: unset; min-width: {ismall}px; min-height: {ismall}px; border-radius: {ri}px; color: {FG}; -gtk-icon-size: {ismall}px; margin-left: {gs}px; }}
.gl-search-replace-all:hover {{ background-color: {HOVER}; }}
.gl-search-replace-all:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-search-error {{ color: {ERROR}; }}
.gl-field-toggle {{ all: unset; min-width: {ismall}px; min-height: {toggle_h}px; padding: 0; margin-left: {gs}px; border-radius: {ri}px; color: {FG}; font-size: {tsmall}px; }}
.gl-field-toggle:hover {{ background-color: {HOVER}; }}
.gl-field-toggle:checked {{ background-color: {SELECTED}; }}
.gl-search-again {{ all: unset; min-width: {ismall}px; min-height: {ismall}px; border-radius: {ri}px; color: {FG}; -gtk-icon-size: {ismall}px; margin-left: {gs}px; }}
.gl-search-again:hover {{ background-color: {HOVER}; }}
.gl-search-again:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-banner {{ padding: {gs}px {gm}px; background-color: alpha(@accent_color, 0.18); border-bottom: {hair}px solid {RULE}; }}
.gl-banner label {{ color: {FG}; font-size: {trow}px; }}
.gl-banner-button {{ all: unset; min-height: {banner_h}px; padding: 0 {gm}px; border-radius: {ri}px; color: {FG}; font-size: {trow}px; }}
.gl-banner-button:hover {{ background-color: {HOVER}; }}
.gl-banner-button:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-status {{ min-height: {status_h}px; padding: 0 {gm}px; }}
.gl-status label {{ color: alpha({FG}, 0.75); font-size: {tsmall}px; }}
.gl-status-bar {{ color: {FG}; }}
.gl-status-problems {{ all: unset; color: alpha({FG}, 0.75); font-size: {tsmall}px; padding: 0 {gs}px; border-radius: {r}px; }}
.gl-status-problems:hover {{ background-color: {HOVER}; }}
.gl-status-problems:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-problems-head {{ padding: {gs}px {gm}px; }}
.gl-problem-icon {{ -gtk-icon-size: {tsmall}px; margin-right: {gs}px; }}
.gl-outline-head {{ padding: {gs}px {gm}px; }}
.gl-outline-source {{ margin-top: {gs}px; color: alpha({FG}, 0.75); font-size: {tsmall}px; }}
.gl-outline-icon {{ -gtk-icon-size: {tsmall}px; margin-right: {gs}px; }}
.gl-outline-page .gl-outline-detail {{ color: alpha({FG}, 0.6); font-size: {tsmall}px; margin-left: {gs}px; }}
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
.gl-tree-expander {{ all: unset; min-width: {small_icon}px; min-height: {small_icon}px; -gtk-icon-size: {small_icon}px; color: alpha({FG}, 0.75); border-radius: {ri}px; }}
.gl-tree-expander:hover {{ background-color: {HOVER}; }}
.gl-tree-empty {{ padding: {gm}px; font-size: {trow}px; color: alpha({FG}, 0.75); }}
.gl-sidebar-open {{ all: unset; min-height: {banner_h}px; padding: 0 {gm}px; border: {thin}px solid {OUTLINE}; border-radius: {rp}px; color: {FG}; font-size: {trow}px; }}
.gl-sidebar-open:hover {{ background-color: {HOVER}; }}
.gl-sidebar-open:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
.gl-segments {{ border: {hair}px solid {RULE}; border-radius: {rp}px; padding: {hair}px; margin-left: {gs}px; }}
.gl-segment {{ all: unset; min-height: {small_h}px; padding: {hair}px {gs}px; border-radius: {rp}px; color: {FG}; font-size: {tsmall}px; }}
.gl-segment:hover {{ background-color: {HOVER}; }}
.gl-segment:checked {{ background-color: {SELECTED}; }}
.gl-segment:focus-visible {{ box-shadow: 0 0 0 {thin}px {FOCUS_RING}; }}
/* The Settings header's page switcher (M2e r1): the same segment row as the
   sidebar's Files | Search, with no leading margin when HeaderBar centres it.
   It sits in a scroller so a narrow dialog scrolls instead of cutting a
   label; the scroller itself is invisible. */
.gl-segments.gl-settings-switcher {{ margin-left: 0; }}
.gl-settings-switcher-scroll {{ background-color: transparent; }}
.gl-search-summary-row {{ margin-top: {gs}px; }}
.gl-search-summary {{ color: {FG}; font-size: {tsmall}px; }}
.gl-search-error {{ color: {ERROR}; font-size: {tsmall}px; margin-top: {gs}px; }}
.gl-search-count {{ color: alpha({FG}, 0.6); font-size: {tsmall}px; margin-left: {gm}px; }}
.gl-search-line {{ font-size: {trow}px; }}
.gl-search-hit-line {{ color: alpha({FG}, 0.85); }}
.gl-quick-backdrop {{ background-color: alpha({BG}, 0.35); }}
.gl-quick {{ background-color: {RAISED}; border: {mid}px solid {OUTLINE}; border-radius: {r}px; padding: {gm}px; }}
.gl-quick .gl-field {{ margin-bottom: {gs}px; }}
.gl-quick listview, .gl-quick listview > row, .gl-quick scrolledwindow, .gl-quick viewport {{ background-color: transparent; }}
.gl-quick listview > row {{ min-height: {dirrow}px; border-radius: {ri}px; }}
.gl-quick listview > row:selected {{ background-color: alpha(@accent_bg_color, 0.45); }}
.gl-quick listview > row:hover {{ background-color: {HOVER}; }}
.gl-quick-row {{ min-height: {dirrow}px; padding: 0 {gs}px; }}
.gl-quick-name {{ color: {FG}; font-size: {trow}px; }}
.gl-quick-folder {{ color: alpha({FG}, 0.6); font-size: {tsmall}px; margin-left: {gm}px; }}
.gl-quick-hint {{ color: alpha({FG}, 0.75); font-size: {tsmall}px; padding: 0 0 {gs}px 0; }}
/* M3b: hover, signature and completion documentation. */
.gl-hover, .gl-signature {{ background-color: {RAISED}; color: {FG}; border: {thin}px solid {OUTLINE}; border-radius: {r}px; padding: {gm}px; }}
.gl-hover-text, .gl-signature-text {{ color: {FG}; font-size: {trow}px; }}
.gl-signature-footer {{ color: alpha({FG}, 0.65); font-size: {tsmall}px; }}
.gl-completion-detail {{ color: alpha({FG}, 0.6); }}
.gl-completion-icon {{ -gtk-icon-size: {trow}px; }}

/* M3c: definition picker, symbol rename and reference results. */
.gl-code-popover > contents {{ background-color: {RAISED}; color: {FG}; border: {thin}px solid {OUTLINE}; border-radius: {r}px; padding: {gm}px; }}
.gl-definition-list {{ background: transparent; color: {FG}; }}
.gl-definition-row {{ padding: {gs}px {gm}px; font-size: {trow}px; }}
.gl-reference-summary {{ color: {FG}; font-size: {trow}px; padding: {gs}px; }}
.gl-code-rename {{ color: {FG}; font-size: {trow}px; }}",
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

/// One tab pill's outer width. The design width grows with the interface text
/// so a doubled font is not squeezed into the design pill, but it stops at
/// 1.5×: past that the title ellipsizes rather than taking the whole strip.
/// It never shrinks below the design width, so small text keeps today's pill.
/// The horizontal padding stays a design-token size.
pub fn tab_pill_width(scale: f64, ui_text_size: f64) -> i32 {
    let factor = ui_text_size.clamp(1.0, 1.5);
    ((f64::from(scaled(PILL_W, scale)) * factor).round() as i32).max(1)
}

/// The pill's content box: the outer width less its design padding and border.
pub fn tab_pill_content_width(scale: f64, ui_text_size: f64) -> i32 {
    (tab_pill_width(scale, ui_text_size) - 2 * scaled(GAP_M, scale) - 2 * scaled(LINE_MID, scale))
        .max(1)
}

/// How many characters a tab title can show in one pill: the content width
/// after the ✕ and its margin, divided by an average character width. The
/// label ellipsizes beyond this, so a grown font never makes a pill overlap
/// its neighbour on the fixed strip.
pub fn tab_title_chars(scale: f64, ui_text_size: f64) -> i32 {
    let content = (tab_pill_content_width(scale, ui_text_size)
        - scaled(ICON_TAB_CLOSE, scale)
        - scaled(GAP_M, scale))
    .max(1);
    let text = ui_text_px(TEXT_CONTROL, scale, ui_text_size).max(1);
    ((f64::from(content) / (f64::from(text) * 0.55)).floor() as i32).clamp(4, 48)
}

/// Shorten a title to `chars` display cells, ending in `…` when it had to be
/// cut. A title that already fits is returned unchanged. This is the visible
/// half of `tab_title_chars`: the label's Pango ellipsis is a second guard, but
/// this makes an 8-character name in a 7-character budget read `wrap.t…`.
pub fn tab_title(title: &str, chars: i32) -> String {
    let limit = chars.max(1) as usize;
    let count = title.chars().count();
    if count <= limit {
        return title.to_string();
    }
    if limit == 1 {
        return "…".to_string();
    }
    let mut shown: String = title.chars().take(limit - 1).collect();
    shown.push('…');
    shown
}

/// The quick-open panel's width: `QUICK_W` at the scale, clamped to the
/// window's width minus the same `gap-m` on each side that `QuickOpen` uses.
/// A window narrower than the panel must show the whole panel, not clip it.
pub fn quick_panel_width(window_width: i32, scale: f64) -> i32 {
    let wanted = scaled(QUICK_W, scale);
    if window_width <= 0 {
        return wanted;
    }
    wanted.min((window_width - 2 * scaled(GAP_M, scale)).max(1))
}

/// The whole ☰ menu's greatest height: the window minus the usual `gap-m`
/// margins, never below one of its own scroll lists. A short window scrolls
/// the menu instead of clipping it.
pub fn menu_panel_height(window_height: i32, scale: f64) -> i32 {
    if window_height <= 0 {
        return scaled(720.0, scale);
    }
    (window_height - 2 * scaled(GAP_M, scale)).max(1)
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
/// `overflow` behaviour. The strip's pills grow with the interface text, so
/// `ui_text_size` is part of the fit at every width.
pub fn header_fits(
    available: i32,
    pills: usize,
    window_buttons: usize,
    scale: f64,
    ui_text_size: f64,
) -> Fit {
    let p = |token: f64| scaled(token, scale);
    let strip_width = if pills == 0 {
        0
    } else {
        pills as i32 * tab_pill_width(scale, ui_text_size) + (pills as i32 - 1) * p(GAP_L)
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
        // The reading colours are the brief's one exception: their fixed base
        // colours live in tokens and the class names legitimately say "gray".
        let theme_only = plain
            .replace("gl-reading-gray", "")
            .replace("gl-reading-paper", "")
            .replace(READING_GRAY_BG, "")
            .replace(READING_PAPER_BG, "");
        for bad in [
            "#", "rgb(", "hsl(", "red", "white", "black", "gray", "green",
        ] {
            assert!(!theme_only.contains(bad), "colour literal {bad:?}");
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
    fn the_tile_focus_ring_sits_outside_the_border_at_full_accent() {
        let plain = css(1.0, None, PLAIN);
        assert!(plain.contains(
            ".gl-tile.focused { outline: 2px solid @accent_color; outline-offset: 4px; }"
        ));
        let half = css(0.5, None, PLAIN);
        assert!(half.contains(
            ".gl-tile.focused { outline: 1px solid @accent_color; outline-offset: 2px; }"
        ));
    }

    #[test]
    fn the_tile_bar_is_compact_and_joins_at_a_zero_gap() {
        let plain = css(1.0, None, PLAIN);
        for rule in [
            ".gl-tile-bar { min-height: 28px; padding: 4px 16px; border-radius: 12px 12px 0 0; background-color: transparent; color: @window_fg_color; }",
            ".gl-tile-bar label { font-size: 20px; }",
            ".gl-tile.focused .gl-tile-bar { background-color: alpha(@accent_bg_color, 0.35); color: @window_fg_color; }",
            ".gl-tile-close { all: unset; min-width: 16px; min-height: 16px; padding: 0; -gtk-icon-size: 16px; border: 2px solid @window_fg_color; border-radius: 999px; color: @window_fg_color; margin-left: 16px; }",
            ".gl-tile-bar-rule { min-height: 2px; background-color: @accent_color; }",
            ".gl-tile.join-right { border-right-width: 0; border-top-right-radius: 0; border-bottom-right-radius: 0; }",
            ".gl-tile.join-bottom { border-bottom-width: 0; border-bottom-left-radius: 0; border-bottom-right-radius: 0; }",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        assert!(!plain.contains("gl-tile-pill"));
        let half = css(0.5, None, PLAIN);
        assert!(half.contains(".gl-tile-bar { min-height: 14px; padding: 2px 8px;"));
        assert!(half.contains(".gl-tile-close { all: unset; min-width: 8px; min-height: 8px;"));
    }

    #[test]
    fn reading_colours_paint_only_the_editor_surface() {
        let plain = css(1.0, None, PLAIN);
        for rule in [
            "window.gimbal-look .gl-editor.gl-reading-gray, window.gimbal-look .gl-editor.gl-reading-gray > text,",
            "window.gimbal-look .gl-editor-scroll.gl-reading-gray, window.gimbal-look .gl-editor-scroll.gl-reading-gray > viewport { background-color: #353535; }",
            "window.gimbal-look .gl-editor.gl-reading-paper, window.gimbal-look .gl-editor.gl-reading-paper > text,",
            "window.gimbal-look .gl-editor-scroll.gl-reading-paper, window.gimbal-look .gl-editor-scroll.gl-reading-paper > viewport { background-color: #ffffff; }",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        // The header and the sidebar keep the window fill.
        assert!(!plain.contains(".gl-header { background-color: #"));
        assert!(!plain.contains(".gl-tile { background-color: #"));
    }

    #[test]
    fn the_opacity_slider_is_styled_from_the_menu_look() {
        let plain = css(1.0, None, PLAIN);
        for rule in [
            ".gl-opacity-row { min-height: 50px; padding: 8px 16px; }",
            ".gl-opacity-scale trough { min-height: 19px; background-color: shade(@window_bg_color, 0.8); border-radius: 999px; }",
            ".gl-opacity-scale highlight { background-color: @accent_color; border-radius: 999px; }",
            ".gl-opacity-scale slider { min-width: 19px; min-height: 19px; background-color: @accent_color; border-radius: 999px; }",
            ".gl-opacity-scale value { color: @window_fg_color; font-size: 20px; }",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        // The row and slider grow with the interface text like every M2t row.
        let big = css_with_mono(1.0, None, None, PLAIN, 1.0, 2.0);
        assert!(big.contains(".gl-opacity-row { min-height: 54px;"));
        assert!(
            big.contains(".gl-opacity-scale value { color: @window_fg_color; font-size: 40px; }")
        );
    }

    #[test]
    fn the_settings_and_shortcut_rows_use_the_shared_tokens() {
        let plain = css(1.0, None, PLAIN);
        for rule in [
            // A dialog's node is as large as the window, so a background here
            // would hide the window behind the settings.
            ".gl-settings-dialog { color: @window_fg_color; }",
            ".gl-session-dialog { color: @window_fg_color; }",
            ".gl-settings-row { min-height: 50px; }",
            ".gl-settings-name { color: @window_fg_color; font-size: 20px; }",
            ".gl-settings-dialog .gl-segments { margin-left: 8px; }",
            ".gl-segments.gl-settings-switcher { margin-left: 0; }",
            ".gl-settings-switcher-scroll { background-color: transparent; }",
            ".gl-shortcut-chip { padding: 0 8px; border-radius: 999px; background-color: shade(@window_bg_color, 0.8); }",
            ".gl-shortcut-chip .gl-shortcut-key { padding: 1px 4px; border: 2px solid @accent_color; border-radius: 12px; }",
            ".gl-shortcut-warning { color: @error_bg_color; font-size: 14px; }",
        ] {
            assert!(plain.contains(rule), "missing {rule:?}");
        }
        let big = css_with_mono(1.0, None, None, PLAIN, 1.0, 2.0);
        assert!(big.contains(".gl-settings-name { color: @window_fg_color; font-size: 40px; }"));
        assert!(big.contains(".gl-settings-row { min-height: 54px;"));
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
        let mono = css_with_mono(1.0, None, Some("Fira Code"), PLAIN, 1.0, 1.0);
        assert!(mono.contains(".gl-mono, .gl-text { font-family: \"Fira Code\"; }"));
        assert!(mono.contains(".gl-editor { font-family: \"Fira Code\"; font-size: 16px; }"));
        assert!(mono.contains(".gl-text { font-size: 16px; }"));
        assert!(!css(1.0, None, PLAIN).contains("font-family"));
        assert!(
            css_with_mono(1.0, None, None, PLAIN, 1.0, 1.0).contains("font-family: monospace;")
        );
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
        let zoomed = css_with_mono(1.0, None, Some("Iosevka"), PLAIN, 1.5, 1.0);
        assert!(zoomed.contains(".gl-editor { font-family: \"Iosevka\"; font-size: 24px; }"));
        let half = css_with_mono(0.5, None, Some("Iosevka"), PLAIN, 1.0, 1.0);
        assert!(half.contains(".gl-editor { font-family: \"Iosevka\"; font-size: 8px; }"));
    }

    #[test]
    fn opacity_follows_the_config_range() {
        assert!(css(1.0, None, 0.5).contains("alpha(@window_bg_color, 0.50)"));
        assert!(css(1.0, None, 1.0).contains("alpha(@window_bg_color, 1.00)"));
        assert!(css(1.0, None, 1.5).contains("alpha(@window_bg_color, 1.00)"));
    }

    #[test]
    fn interface_text_multiplies_text_but_not_controls() {
        let big = css_with_mono(1.0, None, None, PLAIN, 1.0, 2.0);
        // The window's base UI size and the pill's label both double.
        assert!(big.contains("color: @window_fg_color; font-size: 48px;"));
        assert!(big.contains(".gl-pill label { font-size: 48px; }"));
        // The pill's height grows past its 44 px content box, and its width
        // grows to 1.5× so the larger label has room, but icons and padding
        // stay at their design sizes.
        assert!(big.contains(".gl-pill { all: unset; min-height: 65px;"));
        assert!(big.contains(".gl-pill.tab { min-width: 367px;"));
        assert!(big.contains("-gtk-icon-size: 24px;"));
        // The editor keeps its own zoom.
        assert!(big.contains(".gl-editor { font-family: monospace; font-size: 16px; }"));
        let small = css_with_mono(0.5, None, None, PLAIN, 1.0, 0.75);
        assert!(small.contains("font-size: 9px;"));
        assert!(small.contains(".gl-pill { all: unset; min-height: 21px;"));
    }

    #[test]
    fn quick_open_narrows_to_the_window_before_it_clips() {
        assert_eq!(quick_panel_width(2560, 1.0), 720);
        assert_eq!(quick_panel_width(2560, 2.0), 1440);
        // A 1200 px window at 2.00 leaves 32 px of gap-m on either side.
        assert_eq!(quick_panel_width(1200, 2.0), 1136);
        assert_eq!(quick_panel_width(700, 1.0), 668);
        assert_eq!(quick_panel_width(0, 1.0), 720);
        assert!(quick_panel_width(100, 1.0) >= 1);
    }

    #[test]
    fn the_menu_never_grows_past_the_window() {
        assert_eq!(menu_panel_height(0, 1.0), 720);
        assert_eq!(menu_panel_height(900, 1.0), 868);
        assert_eq!(menu_panel_height(900, 2.0), 836);
        assert_eq!(menu_panel_height(40, 2.0), 1);
    }

    #[test]
    fn a_tab_title_shrinks_as_its_text_grows() {
        assert_eq!(tab_title_chars(1.0, 1.0), 14);
        assert_eq!(tab_title_chars(2.0, 1.0), 14);
        assert_eq!(tab_title_chars(2.0, 2.0), 12);
        assert_eq!(tab_title_chars(0.5, 0.75), 18);
        assert_eq!(tab_title_chars(2.0, 0.75), 18);
        assert_eq!(tab_title_chars(0.5, 2.0), 12);
    }

    #[test]
    fn the_title_budget_fits_the_real_pill_at_the_four_corners() {
        for (scale, text) in [(0.5, 0.75), (0.5, 2.0), (2.0, 0.75), (2.0, 2.0)] {
            let chars = tab_title_chars(scale, text);
            let text_px = ui_text_px(TEXT_CONTROL, scale, text);
            let after_close = tab_pill_content_width(scale, text)
                - scaled(ICON_TAB_CLOSE, scale)
                - scaled(GAP_M, scale);
            assert!(
                f64::from(chars) * f64::from(text_px) * 0.55 <= f64::from(after_close),
                "budget {chars} at {scale}/{text} does not fit {after_close} px"
            );
        }
    }

    #[test]
    fn a_title_over_its_budget_ends_in_an_ellipsis() {
        assert_eq!(tab_title("wrap.txt", 7), "wrap.t…");
        assert_eq!(tab_title("wrap.txt", 8), "wrap.txt");
        assert_eq!(tab_title("main.rs", 14), "main.rs");
        assert_eq!(tab_title("unwrap.txt", 7), "unwrap…");
        assert_eq!(tab_title("abc", 1), "…");
    }

    #[test]
    fn the_pill_grows_with_text_up_to_one_and_a_half_times() {
        assert_eq!(tab_pill_width(1.0, 1.0), 270);
        assert_eq!(tab_pill_width(1.0, 2.0), 405);
        assert_eq!(tab_pill_width(1.0, 3.0), 405);
        // Small text keeps today's design pill; it never shrinks.
        assert_eq!(tab_pill_width(1.0, 0.75), 270);
        assert_eq!(tab_pill_width(2.0, 1.0), 540);
        assert_eq!(tab_pill_width(2.0, 0.75), 540);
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
        let one = header_fits(2560, 1, 3, 1.0, 1.0);
        assert!(one.fits);
        assert_eq!(one.strip_width, 270);
        let fixed = 2 * scaled(HEADER_INSET, 1.0)
            + nav_button_width(1.0)
            + 3 * window_button_width(1.0)
            + scaled(GAP_XL, 1.0);
        assert_eq!(fixed, 48 + 72 + 192 + 32);
        // The last width that still fits one pill is exactly the fixed part
        // plus the pill.
        assert!(header_fits(fixed + 270, 1, 3, 1.0, 1.0).fits);
        assert!(!header_fits(fixed + 269, 1, 3, 1.0, 1.0).fits);
        // Each extra pill costs its width and one gap.
        assert_eq!(
            header_fits(2560, 3, 3, 1.0, 1.0).strip_width,
            3 * 270 + 2 * 24
        );
        // Bigger interface text widens the pill it has to fit.
        assert_eq!(header_fits(2560, 1, 3, 1.0, 2.0).strip_width, 405);
        // Half scale halves all of it.
        let half = header_fits(800, 1, 3, 0.5, 1.0);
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
