// SPDX-License-Identifier: GPL-3.0-or-later
//! `.editorconfig` support, through the pure-Rust `ec4rs` core.
//!
//! The values here only override the config where an `.editorconfig` covers
//! the file; the UI applies the merged result. Loading never fails: a missing
//! or unreadable `.editorconfig` is the empty settings, and a parse error is
//! a warning the caller may log.

use std::path::Path;

use ec4rs::Properties;
use ec4rs::property::{
    Charset, EndOfLine, FinalNewline, IndentSize, IndentStyle, TabWidth, TrimTrailingWs,
};

use crate::format::LineEnding;

/// The editor settings one file's `.editorconfig` chain asks for. `None`
/// means "leave the config's value alone".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorSettings {
    /// The indentation width, from `indent_size` (or `tab_width` through
    /// EditorConfig's fallback rule).
    pub indent_size: Option<u32>,
    /// The width of one literal tab, from `tab_width`.
    pub tab_width: Option<u32>,
    /// `indent_style = space` is `Some(true)`; `tab` is `Some(false)`.
    pub insert_spaces: Option<bool>,
    pub line_ending: Option<LineEnding>,
    pub final_newline: Option<bool>,
    pub trim_trailing_whitespace: Option<bool>,
    /// The GLib charset name for `charset`.
    pub charset: Option<String>,
}

impl EditorSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Read the `.editorconfig` files that cover `path`. A parse error is
/// reported alongside the empty settings.
pub fn load(path: &Path) -> (EditorSettings, Option<String>) {
    match ec4rs::properties_of(path) {
        Ok(properties) => (from_properties(properties), None),
        Err(error) => (
            EditorSettings::default(),
            Some(format!("{}: {error}", path.display())),
        ),
    }
}

fn from_properties(mut properties: Properties) -> EditorSettings {
    properties.use_fallbacks();

    let indent_size = match properties.get::<IndentSize>() {
        Ok(IndentSize::Value(value)) => clamp_indent(value),
        _ => None,
    };
    let tab_width = match properties.get::<TabWidth>() {
        Ok(TabWidth::Value(value)) => clamp_indent(value),
        _ => None,
    };
    let insert_spaces = match properties.get::<IndentStyle>() {
        Ok(IndentStyle::Spaces) => Some(true),
        Ok(IndentStyle::Tabs) => Some(false),
        Err(_) => None,
    };
    let line_ending = match properties.get::<EndOfLine>() {
        Ok(EndOfLine::Lf) => Some(LineEnding::Lf),
        Ok(EndOfLine::CrLf) => Some(LineEnding::CrLf),
        Ok(EndOfLine::Cr) => Some(LineEnding::Cr),
        Err(_) => None,
    };
    let final_newline = match properties.get::<FinalNewline>() {
        Ok(FinalNewline::Value(value)) => Some(value),
        _ => None,
    };
    let trim_trailing_whitespace = match properties.get::<TrimTrailingWs>() {
        Ok(TrimTrailingWs::Value(value)) => Some(value),
        _ => None,
    };
    let charset = properties
        .get::<Charset>()
        .ok()
        .and_then(|charset| charset_name(charset).map(str::to_string));

    EditorSettings {
        indent_size,
        tab_width,
        insert_spaces,
        line_ending,
        final_newline,
        trim_trailing_whitespace,
        charset,
    }
}

/// EditorConfig allows 0, which no editor's tab stop can use. The view's
/// config is bounded the same way (1–16).
fn clamp_indent(value: usize) -> Option<u32> {
    u32::try_from(value)
        .ok()
        .map(|value| value.clamp(1, crate::config::MAX_TAB_WIDTH))
        .filter(|value| *value > 0)
}

/// EditorConfig's charset names to the charsets GLib/GtkSourceView uses.
fn charset_name(charset: Charset) -> Option<&'static str> {
    match charset {
        Charset::Utf8 | Charset::Utf8Bom => Some("UTF-8"),
        Charset::Latin1 => Some("ISO-8859-1"),
        Charset::Utf16Le => Some("UTF-16LE"),
        Charset::Utf16Be => Some("UTF-16BE"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-editorconfig-{label}-{}-{}",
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
    fn a_missing_editorconfig_leaves_every_setting_alone() {
        let dir = dir("missing");
        let (settings, warning) = load(&dir.join("notes.md"));
        assert!(settings.is_empty(), "{settings:?}");
        assert!(warning.is_none(), "{warning:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_standard_properties_are_read() {
        let dir = dir("standard");
        std::fs::write(
            dir.join(".editorconfig"),
            "root = true\n\
             [*.rs]\n\
             indent_style = space\n\
             indent_size = 2\n\
             tab_width = 8\n\
             end_of_line = crlf\n\
             insert_final_newline = false\n\
             trim_trailing_whitespace = true\n\
             charset = utf-8-bom\n",
        )
        .unwrap();
        let (settings, warning) = load(&dir.join("src/main.rs"));
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(settings.indent_size, Some(2));
        assert_eq!(settings.tab_width, Some(8));
        assert_eq!(settings.insert_spaces, Some(true));
        assert_eq!(settings.line_ending, Some(LineEnding::CrLf));
        assert_eq!(settings.final_newline, Some(false));
        assert_eq!(settings.trim_trailing_whitespace, Some(true));
        assert_eq!(settings.charset.as_deref(), Some("UTF-8"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn indent_size_tab_uses_tab_width_and_vice_versa() {
        let dir = dir("fallbacks");
        std::fs::write(
            dir.join(".editorconfig"),
            "[*.nix]\nindent_size = tab\ntab_width = 3\n",
        )
        .unwrap();
        let (settings, _) = load(&dir.join("configuration.nix"));
        assert_eq!(settings.indent_size, Some(3));
        assert_eq!(settings.tab_width, Some(3));

        std::fs::write(
            dir.join(".editorconfig"),
            "[*.toml]\nindent_size = 6\nindent_style = tab\n",
        )
        .unwrap();
        let (settings, _) = load(&dir.join("Cargo.toml"));
        assert_eq!(settings.indent_size, Some(6));
        assert_eq!(settings.tab_width, Some(6));
        assert_eq!(settings.insert_spaces, Some(false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parent_files_apply_and_more_specific_sections_win() {
        let dir = dir("parents");
        let child = dir.join("crates/gt-core/src");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(
            dir.join(".editorconfig"),
            "root = true\n[*]\nindent_size = 4\ncharset = latin1\n\
             [*.rs]\nindent_size = 2\n",
        )
        .unwrap();
        let (settings, _) = load(&child.join("config.rs"));
        assert_eq!(settings.indent_size, Some(2));
        assert_eq!(settings.charset.as_deref(), Some("ISO-8859-1"));
        let (unmatched, _) = load(&child.join("notes.md"));
        assert_eq!(unmatched.indent_size, Some(4));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_file_is_a_warning_not_a_failure() {
        let dir = dir("broken");
        // A valid section, then a line that is neither a header nor `key = value`.
        std::fs::write(
            dir.join(".editorconfig"),
            "[*.rs]\nindent_size = 2\nthis is not editorconfig\n",
        )
        .unwrap();
        let (settings, warning) = load(&dir.join("main.rs"));
        assert!(settings.is_empty(), "{settings:?}");
        assert!(warning.is_some(), "a parse error should be reported");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_charset_names_are_the_glib_ones() {
        assert_eq!(charset_name(Charset::Utf8), Some("UTF-8"));
        assert_eq!(charset_name(Charset::Latin1), Some("ISO-8859-1"));
        assert_eq!(charset_name(Charset::Utf16Le), Some("UTF-16LE"));
        assert_eq!(charset_name(Charset::Utf16Be), Some("UTF-16BE"));
    }
}
