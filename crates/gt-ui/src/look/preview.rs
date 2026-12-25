// SPDX-License-Identifier: GPL-3.0-or-later
//! The Markdown preview page's stylesheet.
//!
//! Like the rest of the look, every colour comes from the live theme (or
//! M2u's fixed reading page) and every size is a design token times the
//! interface scale. The page itself is built by `gt-core`; this module only
//! supplies its CSS, so no other module builds any.

use gt_core::markdown::PageTheme;
use gtk::prelude::*;

use super::Look;
use super::scheme::{self, Reading, Rgb, Theme};
use super::theme;
use super::tokens::{
    READING_GRAY_BG, READING_GRAY_FG, READING_PAPER_BG, READING_PAPER_FG, TEXT_EDITOR, scaled,
};

/// The current page theme for one look.
pub fn page_theme(look: &Look) -> PageTheme {
    let dark = adw::StyleManager::default().is_dark();
    let theme =
        scheme::read_theme(&theme::noctalia_path(), dark).unwrap_or_else(|| scheme::fallback(dark));
    PageTheme::new(css(
        &theme,
        look.reading(),
        look.interface_family().as_deref(),
        look.mono_family().as_deref(),
        scaled(TEXT_EDITOR * look.editor_zoom(), look.scale()),
        look.scale(),
        dark,
    ))
}

/// The page theme for Markdown rendered in its own viewport, where the page
/// stands in for the editor and so has the editor's surface: the window shows
/// through it, unless reading colours give it a fixed page.
pub fn rendered_theme(look: &Look) -> PageTheme {
    let mut theme = page_theme(look);
    if see_through(look) {
        theme.css.push_str(SEE_THROUGH);
    }
    theme
}

const SEE_THROUGH: &str = "html, body { background: transparent; }\n";

/// Without OpenGL, WebKit paints in software and a click on a see-through
/// page wipes it until the next repaint (seen with WebKitGTK 2.54.3 on
/// Broadway, Dec 24, 2026). An opaque page doesn't have the problem.
fn see_through(look: &Look) -> bool {
    look.reading() == Reading::Theme
        && gtk::gdk::Display::default().is_some_and(|display| display.prepare_gl().is_ok())
}

/// What WebKit paints under that page, also before it has loaded.
pub fn rendered_background(look: &Look) -> gtk::gdk::RGBA {
    let hex = match look.reading() {
        Reading::Gray => READING_GRAY_BG.to_string(),
        Reading::Paper => READING_PAPER_BG.to_string(),
        Reading::Theme if see_through(look) => return gtk::gdk::RGBA::TRANSPARENT,
        Reading::Theme => {
            let dark = adw::StyleManager::default().is_dark();
            scheme::read_theme(&theme::noctalia_path(), dark)
                .unwrap_or_else(|| scheme::fallback(dark))
                .bg
                .to_hex()
        }
    };
    gtk::gdk::RGBA::parse(hex).unwrap_or(gtk::gdk::RGBA::TRANSPARENT)
}

/// Pure CSS generation, split from `Look` so the colours and sizes are
/// testable without a display.
#[allow(clippy::too_many_arguments)]
pub fn css(
    theme: &Theme,
    reading: Reading,
    body_font: Option<&str>,
    mono_font: Option<&str>,
    editor_px: i32,
    scale: f64,
    dark: bool,
) -> String {
    let (background, foreground) = match reading {
        Reading::Gray => (
            Rgb::from_hex(READING_GRAY_BG),
            Rgb::from_hex(READING_GRAY_FG),
        ),
        Reading::Paper => (
            Rgb::from_hex(READING_PAPER_BG),
            Rgb::from_hex(READING_PAPER_FG),
        ),
        Reading::Theme => (Some(theme.bg), Some(theme.fg)),
    };
    let background = background.expect("a reading background");
    let foreground = foreground.expect("a reading foreground");
    let accent = theme.accent.with_contrast(background, 4.5);
    let border = foreground.mix(background, 0.24);
    let raised = foreground.mix(background, 0.08);
    let code_background = foreground.mix(background, 0.07);
    let inline_code = foreground.mix(background, 0.12);
    let muted = foreground.mix(background, 0.68);
    let hair = scaled(1.0, scale).max(1);
    let thin = scaled(2.0, scale).max(1);
    let radius = scaled(12.0, scale).max(2);
    let body_family = family(body_font, "sans-serif");
    let mono_family = family(mono_font, "monospace");
    let size = editor_px.max(1);
    let scheme = if dark { "dark" } else { "light" };

    format!(
        "\
:root {{ color-scheme: {scheme}; }}
* {{ box-sizing: border-box; }}
html, body {{ margin: 0; padding: 0; background: {bg}; color: {fg}; }}
body {{ font-family: {body_family}; font-size: {size}px; line-height: 1.55; padding: 1.5em 2em 3em; overflow-wrap: break-word; }}
h1, h2, h3, h4, h5, h6 {{ color: {fg}; line-height: 1.25; margin: 1.4em 0 0.55em; font-weight: 700; }}
h1 {{ font-size: 1.9em; padding-bottom: 0.25em; border-bottom: {thin}px solid {border}; }}
h2 {{ font-size: 1.5em; }}
h3 {{ font-size: 1.25em; }}
h4, h5, h6 {{ font-size: 1.05em; }}
p, ul, ol, blockquote, pre, table, dl {{ margin: 0 0 0.9em; }}
ul, ol {{ padding-left: 1.6em; }}
li {{ margin: 0.2em 0; }}
li > p {{ margin: 0.2em 0; }}
a {{ color: {accent}; text-decoration: none; }}
a:hover {{ text-decoration: underline; }}
strong {{ font-weight: 700; }}
del {{ color: {muted}; }}
blockquote {{ margin-left: 0; padding: 0.2em 1em; border-left: {thin}px solid {accent}; color: {muted}; }}
hr {{ border: 0; border-top: {hair}px solid {accent}; margin: 1.6em 0; }}
code, kbd, samp {{ font-family: {mono_family}; font-size: 0.92em; }}
:not(pre) > code {{ background: {inline_code}; border-radius: {radius}px; padding: 0.1em 0.35em; }}
pre {{ background: {code_background}; border: {hair}px solid {border}; border-radius: {radius}px; padding: 0.8em 1em; overflow: auto; }}
pre code {{ display: block; background: transparent; padding: 0; white-space: pre; }}
table {{ border-collapse: collapse; width: 100%; }}
th, td {{ border: {hair}px solid {accent}; padding: 0.45em 0.7em; text-align: left; vertical-align: top; }}
th {{ background: {raised}; font-weight: 700; }}
thead {{ background: {raised}; }}
img {{ max-width: 100%; height: auto; }}
details {{ border: {hair}px solid {accent}; border-radius: {radius}px; padding: 0.5em 0.8em; margin: 0 0 0.9em; }}
summary {{ cursor: default; font-weight: 700; }}
.task-box {{ display: inline-block; width: 0.9em; height: 0.9em; margin: 0 0.45em 0 -1.35em; border: {thin}px solid {accent}; border-radius: 3px; vertical-align: -0.08em; text-align: center; line-height: 0.85em; color: {bg}; }}
.task-box.checked {{ background: {accent}; border-color: {accent}; }}
.task-box.checked::after {{ content: \"✓\"; font-size: 0.8em; }}
li:has(> .task-box, > p > .task-box) {{ list-style: none; }}
.footnote-reference a {{ font-size: 0.8em; }}
.footnotes, .footnote-definition {{ color: {muted}; font-size: 0.92em; }}
.footnotes {{ border-top: {hair}px solid {border}; margin-top: 2em; padding-top: 0.8em; }}
.footnote-definition {{ margin: 0 0 0.6em; }}
::selection {{ background: {accent}; color: {bg}; }}
",
        bg = background.to_hex(),
        fg = foreground.to_hex(),
        accent = accent.to_hex(),
        border = border.to_hex(),
        raised = raised.to_hex(),
        code_background = code_background.to_hex(),
        inline_code = inline_code.to_hex(),
        muted = muted.to_hex(),
        hair = hair,
        thin = thin,
        radius = radius,
        body_family = body_family,
        mono_family = mono_family,
        size = size,
        scheme = scheme,
    )
}

fn family(family: Option<&str>, fallback: &str) -> String {
    match family.map(str::trim).filter(|family| !family.is_empty()) {
        Some(family) => format!(
            "\"{}\", {fallback}",
            family.replace(['"', '\\', ';', '{', '}', '\n', '\r'], "")
        ),
        None => fallback.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> Theme {
        scheme::fallback(true)
    }

    #[test]
    fn the_page_uses_the_theme_and_the_editors_fonts() {
        let css = css(
            &theme(),
            Reading::Theme,
            Some("Cantarell"),
            Some("Iosevka"),
            20,
            1.0,
            true,
        );
        assert!(
            css.contains("font-family: \"Cantarell\", sans-serif;"),
            "{css}"
        );
        assert!(
            css.contains("font-family: \"Iosevka\", monospace;"),
            "{css}"
        );
        assert!(css.contains("font-size: 20px;"), "{css}");
        assert!(
            css.contains(&format!("background: {}", theme().bg.to_hex())),
            "{css}"
        );
        assert!(css.contains("pre {"), "{css}");
        assert!(!css.contains("@window_bg_color"), "{css}");
    }

    #[test]
    fn a_task_has_its_box_and_no_bullet() {
        let css = css(&theme(), Reading::Theme, None, None, 16, 1.0, true);
        assert!(
            css.contains("li:has(> .task-box, > p > .task-box) { list-style: none; }"),
            "{css}"
        );
    }

    #[test]
    fn a_page_in_place_only_overrides_the_background() {
        // It comes last, so it wins over the opaque page rule before it.
        assert_eq!(SEE_THROUGH, "html, body { background: transparent; }\n");
        let css = css(&theme(), Reading::Theme, None, None, 16, 1.0, true);
        assert!(css.contains("html, body { margin: 0; padding: 0; background: #"));
    }

    #[test]
    fn reading_colours_give_the_preview_the_editors_fixed_page() {
        let gray = css(&theme(), Reading::Gray, None, None, 16, 1.0, true);
        assert!(
            gray.contains(&format!("background: {READING_GRAY_BG}")),
            "{gray}"
        );
        assert!(
            gray.contains(&format!("color: {READING_GRAY_FG}")),
            "{gray}"
        );
        let paper = css(&theme(), Reading::Paper, None, None, 16, 1.0, false);
        assert!(
            paper.contains(&format!("background: {READING_PAPER_BG}")),
            "{paper}"
        );
        assert!(
            paper.contains(&format!("color: {READING_PAPER_FG}")),
            "{paper}"
        );
    }

    #[test]
    fn the_scale_and_zoom_change_every_pixel_size() {
        let plain = css(&theme(), Reading::Theme, None, None, 16, 1.0, true);
        let big = css(&theme(), Reading::Theme, None, None, 32, 2.0, true);
        assert!(plain.contains("font-size: 16px;"), "{plain}");
        assert!(big.contains("font-size: 32px;"), "{big}");
        assert!(big.contains("border-radius: 24px;"), "{big}");
    }

    #[test]
    fn a_font_family_cannot_break_out_of_the_css() {
        let css = css(
            &theme(),
            Reading::Theme,
            Some("Bad\"; } body { display: none; }"),
            None,
            16,
            1.0,
            true,
        );
        assert!(
            css.contains("body { font-family: \"Bad  body  display: none \", sans-serif;"),
            "{css}"
        );
        assert!(!css.contains("} body {"), "{css}");
    }
}
