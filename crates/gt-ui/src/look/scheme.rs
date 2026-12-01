// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate a GtkSourceView style scheme from Noctalia's GTK colours.
//!
//! Noctalia writes `~/.config/gtk-4.0/noctalia.css` with `@define-color`
//! lines (some of them `@references` to other lines). This module reads that
//! file and the files it imports, resolves the references, and renders a
//! style-scheme XML (`id="gimbal"`) whose colours are all computed from those
//! roles. No colour literal from the theme is copied into the source: the
//! mapping table below is the only place the scheme names live.
//!
//! The file is written to `$XDG_DATA_HOME/gimbal-text/styles/gimbal.xml` and
//! picked up through `StyleSchemeManager`'s search path. Nothing here needs a
//! display, so the parsing and colour maths are unit-tested.

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

/// The scheme's id, which `color_scheme` never names (it is "follow").
pub const SCHEME_ID: &str = "gimbal";
pub const SCHEME_NAME: &str = "Gimbal";

/// Every style the mapping table promises. The test renders the scheme and
/// checks that each one is present.
#[cfg(test)]
pub const REQUIRED_STYLES: &[&str] = &[
    "text",
    "keyword",
    "def:keyword",
    "def:preprocessor",
    "def:statement",
    "type",
    "def:type",
    "function",
    "def:function",
    "def:builtin",
    "string",
    "def:string",
    "constant",
    "def:constant",
    "number",
    "def:number",
    "comment",
    "def:comment",
    "def:identifier",
    "def:special-char",
    "def:special-constant",
    "def:operator",
    "def:emphasis",
    "def:strong-emphasis",
    "def:link-text",
    "def:link-destination",
    "def:inline-code",
    "def:monospace",
    "def:list-marker",
    "def:blockquote-marker",
    "error",
    "def:error",
    "def:heading",
    "line-numbers",
    "current-line",
    "current-line-number",
    "selection",
    "search-match",
    "bracket-match",
    "draw-spaces",
];

/// A colour with 0.0–1.0 channels. Alpha is applied only when writing the
/// scheme, because the theme's role colours are opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Rgb {
    pub fn new(r: f64, g: f64, b: f64) -> Self {
        Self {
            r: r.clamp(0.0, 1.0),
            g: g.clamp(0.0, 1.0),
            b: b.clamp(0.0, 1.0),
        }
    }

    /// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`. The alpha, if any, is
    /// ignored: the roles this module reads are opaque fills.
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.trim().strip_prefix('#')?;
        let expand = |pair: &str| u8::from_str_radix(pair, 16).ok();
        let (r, g, b) = match digits.len() {
            3 | 4 => {
                let mut chars = digits.chars().map(|c| c.to_digit(16));
                let r = chars.next()?? as f64 * 17.0;
                let g = chars.next()?? as f64 * 17.0;
                let b = chars.next()?? as f64 * 17.0;
                (r, g, b)
            }
            6 | 8 => (
                expand(&digits[0..2])? as f64,
                expand(&digits[2..4])? as f64,
                expand(&digits[4..6])? as f64,
            ),
            _ => return None,
        };
        Some(Self::new(r / 255.0, g / 255.0, b / 255.0))
    }

    pub fn to_hex(self) -> String {
        let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!(
            "#{:02x}{:02x}{:02x}",
            channel(self.r),
            channel(self.g),
            channel(self.b)
        )
    }

    /// `#rrggbbaa`, the form `GtkSourceView`'s `<color>` tags accept for a
    /// translucent fill (they require a leading `#`).
    pub fn to_hex_alpha(self, alpha: f64) -> String {
        let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            channel(self.r),
            channel(self.g),
            channel(self.b),
            (alpha.clamp(0.0, 1.0) * 255.0).round() as u8
        )
    }

    /// `self` at `amount`, `other` for the rest. So
    /// `fg.mix(bg, 0.45)` is "the foreground mixed 45 % into the
    /// background", as the brief's table says.
    pub fn mix(self, other: Self, amount: f64) -> Self {
        let amount = amount.clamp(0.0, 1.0);
        Self::new(
            self.r * amount + other.r * (1.0 - amount),
            self.g * amount + other.g * (1.0 - amount),
            self.b * amount + other.b * (1.0 - amount),
        )
    }

    /// Rotate the hue in HSL, keeping saturation and lightness. The table
    /// uses ±60°, ±120° and +120°; a turn is allowed to cross 0°.
    pub fn hue_turn(self, degrees: f64) -> Self {
        let (h, s, l) = self.to_hsl();
        Self::from_hsl((h + degrees).rem_euclid(360.0), s, l)
    }

    fn to_hsl(self) -> (f64, f64, f64) {
        let max = self.r.max(self.g).max(self.b);
        let min = self.r.min(self.g).min(self.b);
        let l = (max + min) / 2.0;
        if (max - min).abs() < f64::EPSILON {
            return (0.0, 0.0, l);
        }
        let d = max - min;
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let h = if max == self.r {
            ((self.g - self.b) / d + if self.g < self.b { 6.0 } else { 0.0 }) * 60.0
        } else if max == self.g {
            ((self.b - self.r) / d + 2.0) * 60.0
        } else {
            ((self.r - self.g) / d + 4.0) * 60.0
        };
        (h, s, l)
    }

    fn from_hsl(h: f64, s: f64, l: f64) -> Self {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let h = h.rem_euclid(360.0) / 60.0;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c / 2.0;
        Self::new(r + m, g + m, b + m)
    }
}

/// The roles the scheme is built from. The parser fills any missing role
/// from [`fallback`], so a partial Noctalia file still yields a scheme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub fg: Rgb,
    pub bg: Rgb,
    pub accent: Rgb,
    pub accent_bg: Rgb,
    pub error_bg: Rgb,
}

/// The built-in Adwaita roles, used when Noctalia's file is missing (or a
/// role in it is). These are the only colour literals in this module; every
/// scheme colour is derived from a `Theme`.
pub fn fallback(dark: bool) -> Theme {
    if dark {
        Theme {
            fg: Rgb::new(1.0, 1.0, 1.0),
            bg: Rgb::new(0.133, 0.133, 0.149),
            accent: Rgb::new(0.471, 0.682, 0.929),
            accent_bg: Rgb::new(0.208, 0.518, 0.894),
            error_bg: Rgb::new(0.753, 0.110, 0.157),
        }
    } else {
        Theme {
            fg: Rgb::new(0.180, 0.204, 0.212),
            bg: Rgb::new(0.980, 0.980, 0.984),
            accent: Rgb::new(0.110, 0.443, 0.847),
            accent_bg: Rgb::new(0.208, 0.518, 0.894),
            error_bg: Rgb::new(0.878, 0.106, 0.141),
        }
    }
}

/// The raw `@define-color` values of a CSS file and its imports.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorTable {
    raw: BTreeMap<String, String>,
}

impl ColorTable {
    /// Read `path` and every file it `@import`s. `None` when the main file
    /// cannot be read; a missing import is skipped.
    pub fn read(path: &Path) -> Option<Self> {
        let mut table = Self::default();
        let mut visiting = HashSet::new();
        table.read_file(path, 0, &mut visiting).ok()?;
        Some(table)
    }

    /// Parse CSS text without following imports. Tests use this; the app
    /// uses [`ColorTable::read`].
    #[cfg(test)]
    pub fn parse_text(text: &str) -> Self {
        let mut table = Self::default();
        table.parse(text);
        table
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.raw.len()
    }

    /// Resolve `name`, following `@name` references. `None` for a missing
    /// name, a reference cycle, or a value that is not a hex colour.
    pub fn resolve(&self, name: &str) -> Option<Rgb> {
        let mut seen = HashSet::new();
        self.resolve_inner(name, 0, &mut seen)
    }

    fn resolve_inner(&self, name: &str, depth: usize, seen: &mut HashSet<String>) -> Option<Rgb> {
        if depth > 16 || !seen.insert(name.to_string()) {
            return None;
        }
        let raw = self.raw.get(name)?.trim();
        if let Some(reference) = raw.strip_prefix('@') {
            return self.resolve_inner(reference.trim(), depth + 1, seen);
        }
        Rgb::from_hex(raw)
    }

    fn read_file(
        &mut self,
        path: &Path,
        depth: usize,
        visiting: &mut HashSet<PathBuf>,
    ) -> io::Result<()> {
        if depth > 4 {
            return Ok(());
        }
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if !visiting.insert(canonical.clone()) {
            return Ok(());
        }
        let text = std::fs::read_to_string(path)?;
        let text = strip_block_comments(&text);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        for line in text.lines() {
            let line = line.trim();
            if let Some(import) = import_target(line) {
                let imported = dir.join(import);
                // A missing import must not lose the main file's colours.
                let _ = self.read_file(&imported, depth + 1, visiting);
                continue;
            }
            if let Some((name, value)) = define(line) {
                self.raw.insert(name.to_string(), value.to_string());
            }
        }
        visiting.remove(&canonical);
        Ok(())
    }

    #[cfg(test)]
    fn parse(&mut self, text: &str) {
        for line in strip_block_comments(text).lines() {
            if let Some((name, value)) = define(line.trim()) {
                self.raw.insert(name.to_string(), value.to_string());
            }
        }
    }
}

/// Remove `/* … */` comments, including ones spanning lines. Noctalia's file
/// starts with one; a hand-written theme may have more.
fn strip_block_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_comment = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                in_comment = false;
            }
        } else if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            in_comment = true;
        } else {
            out.push(ch);
        }
    }
    out
}

fn import_target(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("@import")?.trim();
    let start = rest.find('"')?;
    let rest = &rest[start + 1..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn define(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("@define-color")?.trim();
    let (name, value) = rest.split_once(char::is_whitespace)?;
    let value = value.trim().trim_end_matches(';').trim();
    if name.is_empty() || value.is_empty() {
        return None;
    }
    Some((name.trim(), value))
}

/// Read the theme roles from `path`. A missing file is `None`; a missing
/// role is filled from [`fallback`]. `dark` chooses the fallback palette.
pub fn read_theme(path: &Path, dark: bool) -> Option<Theme> {
    let table = ColorTable::read(path)?;
    let fallback = fallback(dark);
    Some(Theme {
        fg: table.resolve("window_fg_color").unwrap_or(fallback.fg),
        bg: table.resolve("window_bg_color").unwrap_or(fallback.bg),
        accent: table.resolve("accent_color").unwrap_or(fallback.accent),
        accent_bg: table
            .resolve("accent_bg_color")
            .unwrap_or(fallback.accent_bg),
        error_bg: table.resolve("error_bg_color").unwrap_or(fallback.error_bg),
    })
}

/// Render the scheme. The table is the brief's, with the extra
/// `def:`-prefixed ids GtkSourceView's language files use for the same
/// concepts, so a language that asks for `def:number` is coloured like
/// `number`.
pub fn render(theme: &Theme, dark: bool) -> String {
    let keyword = theme.accent;
    let type_ = theme.accent.hue_turn(120.0);
    let function = theme.accent.hue_turn(-120.0);
    let string = theme.accent.hue_turn(60.0);
    let constant = theme.accent.hue_turn(-60.0);
    let comment = theme.fg.mix(theme.bg, 0.45);
    let line_numbers = theme.fg.mix(theme.bg, 0.40);
    let current_line = theme.accent.to_hex_alpha(0.10);
    let selection = theme.accent_bg.to_hex_alpha(0.45);
    let search_match = theme.accent_bg.to_hex_alpha(0.30);
    let fg = theme.fg.to_hex();
    let error = theme.error_bg.to_hex();
    let variant = if dark { "dark" } else { "light" };

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<style-scheme id=\"{SCHEME_ID}\" name=\"{SCHEME_NAME}\" version=\"1.0\">\n"
    ));
    xml.push_str("  <author>Gimbal Text</author>\n");
    xml.push_str("  <description>Generated from the desktop theme.</description>\n");
    xml.push_str("  <metadata>\n");
    xml.push_str(&format!(
        "    <property name=\"variant\">{variant}</property>\n"
    ));
    xml.push_str("  </metadata>\n");

    xml.push_str(&format!(
        "  <color name=\"current_line\" value=\"{current_line}\"/>\n"
    ));
    xml.push_str(&format!(
        "  <color name=\"selection\" value=\"{selection}\"/>\n"
    ));
    xml.push_str(&format!(
        "  <color name=\"search_match\" value=\"{search_match}\"/>\n"
    ));

    // Global styles. `text` deliberately has no background: the window's
    // translucency must show through the editor.
    xml.push_str(&format!("  <style name=\"text\" foreground=\"{fg}\"/>\n"));
    xml.push_str(&format!(
        "  <style name=\"line-numbers\" foreground=\"{}\"/>\n",
        line_numbers.to_hex()
    ));
    xml.push_str("  <style name=\"current-line\" background=\"current_line\"/>\n");
    xml.push_str(&format!(
        "  <style name=\"current-line-number\" background=\"current_line\" foreground=\"{}\"/>\n",
        line_numbers.to_hex()
    ));
    xml.push_str("  <style name=\"selection\" background=\"selection\"/>\n");
    xml.push_str("  <style name=\"search-match\" background=\"search_match\"/>\n");
    xml.push_str(&format!(
        "  <style name=\"draw-spaces\" foreground=\"{}\"/>\n",
        line_numbers.to_hex()
    ));
    xml.push_str(&format!(
        "  <style name=\"bracket-match\" foreground=\"{}\" bold=\"true\" underline=\"single\"/>\n",
        keyword.to_hex()
    ));
    xml.push_str(&format!(
        "  <style name=\"bracket-mismatch\" foreground=\"{error}\" bold=\"true\" underline=\"single\"/>\n"
    ));

    for name in [
        "keyword",
        "def:keyword",
        "def:preprocessor",
        "def:statement",
    ] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{}\" bold=\"true\"/>\n",
            keyword.to_hex()
        ));
    }
    for name in ["type", "def:type"] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{}\"/>\n",
            type_.to_hex()
        ));
    }
    for name in ["function", "def:function", "def:builtin"] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{}\"/>\n",
            function.to_hex()
        ));
    }
    for name in [
        "string",
        "def:string",
        "def:special-char",
        "def:link-destination",
        "def:inline-code",
        "def:monospace",
    ] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{}\"/>\n",
            string.to_hex()
        ));
    }
    for name in [
        "constant",
        "def:constant",
        "def:special-constant",
        "number",
        "def:number",
        "def:decimal",
        "def:floating-point",
        "def:boolean",
        "def:base-n-integer",
    ] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{}\"/>\n",
            constant.to_hex()
        ));
    }
    for name in ["comment", "def:comment", "def:blockquote-marker"] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{}\" italic=\"true\"/>\n",
            comment.to_hex()
        ));
    }
    for name in ["def:identifier", "def:operator"] {
        xml.push_str(&format!("  <style name=\"{name}\" foreground=\"{fg}\"/>\n"));
    }
    xml.push_str(&format!(
        "  <style name=\"def:emphasis\" foreground=\"{fg}\" italic=\"true\"/>\n"
    ));
    xml.push_str(&format!(
        "  <style name=\"def:strong-emphasis\" foreground=\"{fg}\" bold=\"true\"/>\n"
    ));
    xml.push_str(&format!(
        "  <style name=\"def:link-text\" foreground=\"{}\"/>\n",
        keyword.to_hex()
    ));
    xml.push_str(&format!(
        "  <style name=\"def:list-marker\" foreground=\"{}\" bold=\"true\"/>\n",
        keyword.to_hex()
    ));
    for name in ["error", "def:error"] {
        xml.push_str(&format!(
            "  <style name=\"{name}\" foreground=\"{error}\"/>\n"
        ));
    }
    xml.push_str(&format!(
        "  <style name=\"def:heading\" foreground=\"{}\" bold=\"true\"/>\n",
        keyword.to_hex()
    ));
    xml.push_str("</style-scheme>\n");
    xml
}

/// Write the scheme, creating the folder. A temporary file and rename keep a
/// half-written scheme from ever being scanned.
pub fn write(path: &Path, xml: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, xml)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-scheme-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hex_colours_parse_and_print() {
        assert_eq!(
            Rgb::from_hex("#e48867"),
            Some(Rgb::new(228.0 / 255.0, 136.0 / 255.0, 103.0 / 255.0))
        );
        assert_eq!(Rgb::from_hex("#fff"), Some(Rgb::new(1.0, 1.0, 1.0)));
        assert_eq!(
            Rgb::from_hex("#291914"),
            Some(Rgb::new(41.0 / 255.0, 25.0 / 255.0, 20.0 / 255.0))
        );
        assert_eq!(Rgb::from_hex("#gggggg"), None);
        assert_eq!(Rgb::from_hex("e48867"), None);
        assert_eq!(Rgb::from_hex("#12345"), None);
        assert_eq!(Rgb::new(1.0, 0.5, 0.0).to_hex(), "#ff8000");
        assert_eq!(Rgb::new(1.0, 0.5, 0.0).to_hex_alpha(0.45), "#ff800073");
    }

    #[test]
    fn mixing_weights_from_self_to_other() {
        let white = Rgb::new(1.0, 1.0, 1.0);
        let black = Rgb::new(0.0, 0.0, 0.0);
        assert_eq!(white.mix(black, 0.45), Rgb::new(0.45, 0.45, 0.45));
        assert_eq!(white.mix(black, 0.0), black);
        assert_eq!(white.mix(black, 1.0), white);
    }

    #[test]
    fn a_hue_turn_keeps_lightness_and_saturation() {
        let red = Rgb::new(1.0, 0.0, 0.0);
        let green = red.hue_turn(120.0);
        assert!((green.r - 0.0).abs() < 0.001, "{green:?}");
        assert!((green.g - 1.0).abs() < 0.001, "{green:?}");
        assert!((green.b - 0.0).abs() < 0.001, "{green:?}");
        let back = green.hue_turn(-120.0);
        assert!((back.r - 1.0).abs() < 0.001, "{back:?}");
        // A grey has no hue to turn.
        let grey = Rgb::new(0.5, 0.5, 0.5);
        assert_eq!(grey.hue_turn(120.0), grey);
    }

    #[test]
    fn references_are_resolved_in_chains() {
        let table = ColorTable::parse_text(
            r#"
            @define-color base #112233;
            @define-color middle @base;
            @define-color top @middle;
            @define-color missing @nowhere;
            "#,
        );
        let base = Rgb::from_hex("#112233").unwrap();
        assert_eq!(table.resolve("base"), Some(base));
        assert_eq!(table.resolve("middle"), Some(base));
        assert_eq!(table.resolve("top"), Some(base));
        assert_eq!(table.resolve("missing"), None);
        assert_eq!(table.resolve("absent"), None);
    }

    #[test]
    fn a_reference_cycle_does_not_hang() {
        let table = ColorTable::parse_text("@define-color a @b;\n@define-color b @a;\n");
        assert_eq!(table.resolve("a"), None);
    }

    #[test]
    fn comments_and_non_definitions_are_ignored() {
        let table = ColorTable::parse_text(
            r#"
            /*
            @define-color ignored #ffffff;
            */
            @define-color kept #102030; /* trailing */
            :root { --kept: #ffffff; }
            "#,
        );
        assert_eq!(table.len(), 1);
        assert_eq!(table.resolve("kept"), Rgb::from_hex("#102030"));
        assert_eq!(table.resolve("ignored"), None);
    }

    #[test]
    fn imports_are_read_at_their_position() {
        let dir = temp_dir("imports");
        std::fs::write(
            dir.join("base.css"),
            "@define-color accent_color #123456;\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("noctalia.css"),
            "@import url(\"base.css\");\n@define-color window_bg_color @accent_color;\n",
        )
        .unwrap();
        let table = ColorTable::read(&dir.join("noctalia.css")).expect("the main file");
        assert_eq!(table.resolve("accent_color"), Rgb::from_hex("#123456"));
        assert_eq!(table.resolve("window_bg_color"), Rgb::from_hex("#123456"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_partial_theme_uses_the_fallback_for_missing_roles() {
        let dir = temp_dir("partial");
        let path = dir.join("noctalia.css");
        std::fs::write(&path, "@define-color window_fg_color #ffffff;\n").unwrap();
        let theme = read_theme(&path, true).expect("a theme");
        assert_eq!(theme.fg, Rgb::from_hex("#ffffff").unwrap());
        assert_eq!(theme.bg, fallback(true).bg);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(read_theme(&dir.join("missing.css"), false).is_none());
    }

    #[test]
    fn the_generated_xml_has_every_style_and_no_text_background() {
        let theme = fallback(true);
        let xml = render(&theme, true);
        for style in REQUIRED_STYLES {
            assert!(
                xml.contains(&format!("<style name=\"{style}\"")),
                "missing style {style}"
            );
        }
        let text = xml
            .lines()
            .find(|line| line.contains("<style name=\"text\""))
            .expect("the text style");
        assert!(!text.contains("background"), "{text}");
        assert!(xml.contains("<property name=\"variant\">dark</property>"));
        assert!(xml.contains("id=\"gimbal\""));
        // Translucent fills are named colours with an 8-digit value; GtkSourceView
        // requires the leading `#` in a `<color>` tag.
        assert!(xml.contains("<color name=\"current_line\" value=\"#"));
        assert!(xml.contains("<color name=\"selection\" value=\"#"));
        assert!(xml.contains("<style name=\"current-line\" background=\"current_line\"/>"));
        assert!(xml.contains("<style name=\"selection\" background=\"selection\"/>"));
        assert!(!xml.contains("rgba("));
        assert!(!xml.contains("background=\"#"));
    }

    #[test]
    fn writing_creates_the_folder_and_renames_into_place() {
        let dir = temp_dir("write");
        let path = dir.join("styles/gimbal.xml");
        let xml = render(&fallback(false), false);
        write(&path, &xml).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), xml);
        assert!(!dir.join("styles/gimbal.xml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
