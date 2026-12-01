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
/// The two high-contrast reading schemes, also generated here.
pub const GRAY_ID: &str = "gimbal-gray";
pub const GRAY_NAME: &str = "Gimbal Gray";
pub const PAPER_ID: &str = "gimbal-paper";
pub const PAPER_NAME: &str = "Gimbal Paper";

/// Whether `id` is one of this module's generated schemes. They never appear
/// in the scheme chooser; the chooser offers "Follow desktop" and the
/// Reading Colours row instead.
pub fn is_generated(id: &str) -> bool {
    matches!(id, SCHEME_ID | GRAY_ID | PAPER_ID)
}

/// The editor's reading-colour choice. `theme` is today's generated scheme;
/// `gray` and `paper` are the fixed high-contrast schemes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Theme,
    Gray,
    Paper,
}

impl Reading {
    pub fn from_config(value: &str) -> Self {
        match value {
            gt_core::config::READING_GRAY => Self::Gray,
            gt_core::config::READING_PAPER => Self::Paper,
            _ => Self::Theme,
        }
    }

    pub fn id(self) -> Option<&'static str> {
        match self {
            Self::Theme => None,
            Self::Gray => Some(GRAY_ID),
            Self::Paper => Some(PAPER_ID),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Theme => SCHEME_NAME,
            Self::Gray => GRAY_NAME,
            Self::Paper => PAPER_NAME,
        }
    }

    /// The CSS class that makes the editor's own background opaque. `None`
    /// for `theme`, which keeps the window's translucency.
    pub fn css_class(self) -> Option<&'static str> {
        match self {
            Self::Theme => None,
            Self::Gray => Some("gl-reading-gray"),
            Self::Paper => Some("gl-reading-paper"),
        }
    }

    pub fn is_reading(self) -> bool {
        self != Self::Theme
    }

    pub(crate) fn base(self) -> Option<(Rgb, Rgb)> {
        match self {
            Self::Theme => None,
            Self::Gray => Some((
                Rgb::from_hex(crate::look::tokens::READING_GRAY_BG).expect("the gray background"),
                Rgb::from_hex(crate::look::tokens::READING_GRAY_FG).expect("the gray foreground"),
            )),
            Self::Paper => Some((
                Rgb::from_hex(crate::look::tokens::READING_PAPER_BG).expect("the paper background"),
                Rgb::from_hex(crate::look::tokens::READING_PAPER_FG).expect("the paper foreground"),
            )),
        }
    }
}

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

    /// WCAG relative luminance of an opaque colour.
    pub fn relative_luminance(self) -> f64 {
        let channel = |value: f64| {
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG contrast ratio; `black on white` is 21:1 and a colour against
    /// itself is 1:1.
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The colour closest in HSL lightness to `self` that reaches `target`
    /// contrast against `background`. Hue and saturation are kept, so a
    /// scheme's hues still come from the theme. A colour that already meets
    /// the target is returned unchanged.
    pub fn with_contrast(self, background: Self, target: f64) -> Self {
        if self.contrast_ratio(background) >= target {
            return self;
        }
        let (h, s, lightness) = self.to_hsl();
        let mut best: Option<(f64, Self)> = None;
        for step in 0..=1000 {
            let candidate_lightness = f64::from(step) / 1000.0;
            let candidate = Self::from_hsl(h, s, candidate_lightness);
            if candidate.contrast_ratio(background) >= target {
                let distance = (candidate_lightness - lightness).abs();
                if best.is_none_or(|(closest, _)| distance < closest) {
                    best = Some((distance, candidate));
                }
            }
        }
        best.map(|(_, colour)| colour).unwrap_or_else(|| {
            // With saturation at an extreme the search can fail only for a
            // pathological target; black or white is always the best contrast.
            let black = Self::new(0.0, 0.0, 0.0);
            let white = Self::new(1.0, 1.0, 1.0);
            if black.contrast_ratio(background) >= white.contrast_ratio(background) {
                black
            } else {
                white
            }
        })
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
    pub warning_bg: Rgb,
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
            warning_bg: Rgb::new(0.898, 0.647, 0.039),
        }
    } else {
        Theme {
            fg: Rgb::new(0.180, 0.204, 0.212),
            bg: Rgb::new(0.980, 0.980, 0.984),
            accent: Rgb::new(0.110, 0.443, 0.847),
            accent_bg: Rgb::new(0.208, 0.518, 0.894),
            error_bg: Rgb::new(0.878, 0.106, 0.141),
            warning_bg: Rgb::new(0.898, 0.647, 0.039),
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
        warning_bg: table
            .resolve("warning_bg_color")
            .or_else(|| table.resolve("warning_color"))
            .unwrap_or(fallback.warning_bg),
    })
}

/// Render the theme-following scheme. The table is the brief's, with the extra
/// `def:`-prefixed ids GtkSourceView's language files use for the same
/// concepts, so a language that asks for `def:number` is coloured like
/// `number`.
pub fn render(theme: &Theme, dark: bool) -> String {
    render_impl(theme, dark, Reading::Theme)
}

/// Render one of the fixed high-contrast reading schemes. Its base colours
/// are fixed (tokens); the syntax hues still come from `theme`, with their
/// lightness moved until every colour reaches WCAG AA (4.5:1) on that base.
pub fn render_reading(theme: &Theme, dark: bool, reading: Reading) -> String {
    debug_assert!(reading.is_reading());
    render_impl(theme, dark, reading)
}

fn render_impl(theme: &Theme, dark: bool, reading: Reading) -> String {
    let (id, name, variant) = match reading {
        Reading::Theme => (SCHEME_ID, SCHEME_NAME, if dark { "dark" } else { "light" }),
        Reading::Gray => (GRAY_ID, GRAY_NAME, "dark"),
        Reading::Paper => (PAPER_ID, PAPER_NAME, "light"),
    };

    let base = reading.base();
    let (
        keyword,
        type_,
        function,
        string,
        constant,
        comment,
        line_numbers,
        current_line,
        selection,
        search_match,
        error,
        fg,
    ) = if let Some((background, foreground)) = base {
        let keyword = theme.accent.with_contrast(background, AA_CONTRAST);
        let type_ = theme
            .accent
            .hue_turn(120.0)
            .with_contrast(background, AA_CONTRAST);
        let function = theme
            .accent
            .hue_turn(-120.0)
            .with_contrast(background, AA_CONTRAST);
        let string = theme
            .accent
            .hue_turn(60.0)
            .with_contrast(background, AA_CONTRAST);
        let constant = theme
            .accent
            .hue_turn(-60.0)
            .with_contrast(background, AA_CONTRAST);
        let comment = theme
            .fg
            .mix(theme.bg, 0.45)
            .with_contrast(background, AA_CONTRAST);
        let line_numbers = theme
            .fg
            .mix(theme.bg, 0.40)
            .with_contrast(background, AA_CONTRAST);
        let error = theme.error_bg.with_contrast(background, AA_CONTRAST);
        // Fills are blends of the theme's accent into the fixed background.
        // The amount is reduced if needed so the scheme's own text stays AA
        // on top of them.
        let current_line = readable_fill(background, theme.accent, 0.10, foreground).to_hex();
        let selection = readable_fill(background, theme.accent_bg, 0.30, foreground).to_hex();
        let search_match = readable_fill(background, theme.accent_bg, 0.20, foreground).to_hex();
        (
            keyword,
            type_,
            function,
            string,
            constant,
            comment,
            line_numbers,
            current_line,
            selection,
            search_match,
            error,
            foreground.to_hex(),
        )
    } else {
        (
            theme.accent,
            theme.accent.hue_turn(120.0),
            theme.accent.hue_turn(-120.0),
            theme.accent.hue_turn(60.0),
            theme.accent.hue_turn(-60.0),
            theme.fg.mix(theme.bg, 0.45),
            theme.fg.mix(theme.bg, 0.40),
            theme.accent.to_hex_alpha(0.10),
            theme.accent_bg.to_hex_alpha(0.45),
            theme.accent_bg.to_hex_alpha(0.30),
            theme.error_bg,
            theme.fg.to_hex(),
        )
    };

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<style-scheme id=\"{id}\" name=\"{name}\" version=\"1.0\">\n"
    ));
    xml.push_str("  <author>Gimbal Text</author>\n");
    xml.push_str(if reading.is_reading() {
        "  <description>Fixed high-contrast reading colours; syntax hues from the desktop theme.</description>\n"
    } else {
        "  <description>Generated from the desktop theme.</description>\n"
    });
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

    // The theme-following text style deliberately has no background: the
    // window's translucency must show through the editor. The reading schemes
    // do the opposite: their fixed background is what makes the page
    // legible, so the text style paints it.
    if let Some((background, _)) = base {
        xml.push_str(&format!(
            "  <style name=\"text\" foreground=\"{fg}\" background=\"{}\"/>\n",
            background.to_hex()
        ));
    } else {
        xml.push_str(&format!("  <style name=\"text\" foreground=\"{fg}\"/>\n"));
    }
    xml.push_str(&format!(
        "  <style name=\"line-numbers\" foreground=\"{}\"/>\n",
        line_numbers.to_hex()
    ));
    xml.push_str("  <style name=\"current-line\" background=\"current_line\"/>\n");
    xml.push_str(&format!(
        "  <style name=\"current-line-number\" background=\"current_line\" foreground=\"{}\"/>\n",
        line_numbers.to_hex()
    ));
    if reading.is_reading() {
        // The fills keep the scheme's text at AA, but a syntax colour is only
        // guaranteed readable against the page, not against every fill. The
        // reading schemes make selected and search-matched text the scheme's
        // own foreground so those backgrounds stay legible too.
        xml.push_str(&format!(
            "  <style name=\"selection\" background=\"selection\" foreground=\"{fg}\"/>\n"
        ));
        xml.push_str(&format!(
            "  <style name=\"search-match\" background=\"search_match\" foreground=\"{fg}\"/>\n"
        ));
    } else {
        xml.push_str("  <style name=\"selection\" background=\"selection\"/>\n");
        xml.push_str("  <style name=\"search-match\" background=\"search_match\"/>\n");
    }
    xml.push_str(&format!(
        "  <style name=\"draw-spaces\" foreground=\"{}\"/>\n",
        line_numbers.to_hex()
    ));
    xml.push_str(&format!(
        "  <style name=\"bracket-match\" foreground=\"{}\" bold=\"true\" underline=\"single\"/>\n",
        keyword.to_hex()
    ));
    xml.push_str(&format!(
        "  <style name=\"bracket-mismatch\" foreground=\"{}\" bold=\"true\" underline=\"single\"/>\n",
        error.to_hex()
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
            "  <style name=\"{name}\" foreground=\"{}\"/>\n",
            error.to_hex()
        ));
    }
    xml.push_str(&format!(
        "  <style name=\"def:heading\" foreground=\"{}\" bold=\"true\"/>\n",
        keyword.to_hex()
    ));
    xml.push_str("</style-scheme>\n");
    xml
}

/// WCAG AA is 4.5:1. The reading schemes aim slightly above it so that
/// rounding to 8-bit hex cannot leave a colour just under the threshold.
pub(crate) const AA_CONTRAST: f64 = 4.6;

/// A blend of `tint` into `background` at `amount`, reduced if necessary so
/// `fg` keeps at least 4.5:1 against it. The reading schemes use this for the
/// current-line, selection and search fills.
fn readable_fill(background: Rgb, tint: Rgb, amount: f64, fg: Rgb) -> Rgb {
    let mut amount = amount.clamp(0.0, 1.0);
    while amount > 0.0 {
        // `mix` takes the *first* colour at `amount`; call it the other way
        // round so this is a little tint in the background, not the other way.
        let fill = tint.mix(background, amount);
        if fg.contrast_ratio(fill) >= AA_CONTRAST {
            return fill;
        }
        amount -= 0.02;
    }
    background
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
    fn contrast_arithmetic_matches_the_known_pairs() {
        let black = Rgb::new(0.0, 0.0, 0.0);
        let white = Rgb::new(1.0, 1.0, 1.0);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 0.001);
        assert!((white.contrast_ratio(white) - 1.0).abs() < 0.001);
        let grey = Rgb::from_hex("#777777").unwrap();
        assert!((grey.contrast_ratio(white) - 4.478).abs() < 0.01);
        assert!((white.relative_luminance() - 1.0).abs() < 1e-9);
        assert!(black.relative_luminance() < 1e-9);
    }

    #[test]
    fn with_contrast_keeps_the_hue_and_reaches_the_target() {
        let background = Rgb::from_hex(crate::look::tokens::READING_GRAY_BG).unwrap();
        let seed = Rgb::new(0.10, 0.30, 0.80);
        let adjusted = seed.with_contrast(background, 4.5);
        assert!(
            adjusted.contrast_ratio(background) >= 4.5,
            "{adjusted:?} on {background:?}"
        );
        let (hue, saturation, _) = seed.to_hsl();
        let (adjusted_hue, adjusted_saturation, _) = adjusted.to_hsl();
        assert!((hue - adjusted_hue).abs() < 0.01, "{hue} → {adjusted_hue}");
        assert!((saturation - adjusted_saturation).abs() < 0.01);
        // A colour that already passes is untouched.
        let white = Rgb::new(1.0, 1.0, 1.0);
        assert_eq!(white.with_contrast(background, 4.5), white);
    }

    #[test]
    fn the_reading_base_colours_reach_twelve_to_one() {
        for reading in [Reading::Gray, Reading::Paper] {
            let (background, foreground) = reading.base().unwrap();
            let ratio = foreground.contrast_ratio(background);
            assert!(
                ratio >= 12.0,
                "{} {} is {ratio:.2}:1",
                reading.name(),
                background.to_hex()
            );
        }
        assert_eq!(
            Reading::from_config(gt_core::config::READING_GRAY),
            Reading::Gray
        );
        assert_eq!(
            Reading::from_config(gt_core::config::READING_PAPER),
            Reading::Paper
        );
        assert_eq!(
            Reading::from_config(gt_core::config::READING_THEME),
            Reading::Theme
        );
        assert!(is_generated(GRAY_ID) && is_generated(PAPER_ID) && is_generated(SCHEME_ID));
        assert!(!is_generated("Adwaita"));
    }

    /// Every literal colour a reading scheme uses as a foreground must reach
    /// WCAG AA on its fixed background. Named fills are checked separately.
    #[test]
    fn every_reading_syntax_colour_reaches_four_point_five_to_one() {
        let theme = fallback(false);
        for reading in [Reading::Gray, Reading::Paper] {
            let (background, foreground) = reading.base().unwrap();
            let xml = render_reading(&theme, false, reading);
            let mut checked = 0;
            for line in xml.lines() {
                let Some(start) = line.find("foreground=\"#") else {
                    continue;
                };
                let rest = &line[start + "foreground=\"#".len()..];
                let digits = rest.split('"').next().unwrap();
                let colour = Rgb::from_hex(&format!("#{digits}")).expect("a literal colour");
                let ratio = colour.contrast_ratio(background);
                assert!(
                    ratio >= 4.5,
                    "{}: {} on {} is {ratio:.2}:1 — {line}",
                    reading.name(),
                    colour.to_hex(),
                    background.to_hex()
                );
                checked += 1;
            }
            assert!(
                checked >= 10,
                "only {checked} literal colours in {reading:?}"
            );

            // The fills keep the scheme's own text readable.
            for name in ["current_line", "selection", "search_match"] {
                let marker = format!("<color name=\"{name}\" value=\"#");
                let start = xml.find(&marker).unwrap_or_else(|| panic!("{name}"));
                let rest = &xml[start + marker.len()..];
                let digits = rest.split('"').next().unwrap();
                let fill = Rgb::from_hex(&format!("#{digits}")).expect("a fill");
                let ratio = foreground.contrast_ratio(fill);
                assert!(
                    ratio >= 4.5,
                    "{}'s {name} leaves {ratio:.2}:1 for the text",
                    reading.name()
                );
            }
        }
    }

    #[test]
    fn the_focused_pane_tint_keeps_the_title_readable() {
        // CSS paints `alpha(@accent_bg_color, 0.35)` over the tile's raised
        // fill. The scheme parser carries the window fill rather than the
        // card fill; both are close enough for this bound, and the fallback
        // roles are the colours the compositor composites.
        for dark in [true, false] {
            let theme = fallback(dark);
            let tint = theme.bg.mix(theme.accent_bg, 0.35);
            let ratio = theme.fg.contrast_ratio(tint);
            assert!(
                ratio >= 4.5,
                "focused bar title is {ratio:.2}:1 in {}",
                if dark { "dark" } else { "light" }
            );
        }
    }

    #[test]
    fn a_reading_scheme_paints_its_own_fixed_background() {
        let theme = fallback(true);
        let gray = render_reading(&theme, true, Reading::Gray);
        assert!(gray.contains("id=\"gimbal-gray\""));
        assert!(gray.contains("<property name=\"variant\">dark</property>"));
        assert!(gray.contains(&format!(
            "<style name=\"text\" foreground=\"#ffffff\" background=\"{}\"/>",
            crate::look::tokens::READING_GRAY_BG
        )));
        assert!(gray.contains(
            "<style name=\"selection\" background=\"selection\" foreground=\"#ffffff\"/>"
        ));
        assert!(gray.contains(
            "<style name=\"search-match\" background=\"search_match\" foreground=\"#ffffff\"/>"
        ));
        let paper = render_reading(&theme, true, Reading::Paper);
        assert!(paper.contains("id=\"gimbal-paper\""));
        assert!(paper.contains("<property name=\"variant\">light</property>"));
        assert!(paper.contains(&format!(
            "<style name=\"text\" foreground=\"#111111\" background=\"{}\"/>",
            crate::look::tokens::READING_PAPER_BG
        )));
        assert!(paper.contains(
            "<style name=\"selection\" background=\"selection\" foreground=\"#111111\"/>"
        ));
        assert!(paper.contains(
            "<style name=\"search-match\" background=\"search_match\" foreground=\"#111111\"/>"
        ));
        // The theme scheme still has no background.
        let theme_xml = render(&theme, true);
        let text = theme_xml
            .lines()
            .find(|line| line.contains("<style name=\"text\""))
            .unwrap();
        assert!(!text.contains("background"), "{text}");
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
