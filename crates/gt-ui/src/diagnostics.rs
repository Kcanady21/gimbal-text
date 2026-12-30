// SPDX-License-Identifier: GPL-3.0-or-later
//! Diagnostics as the UI carries them: severity, a character range on one
//! line, the message, and the gutter icon.
//!
//! LSP positions are UTF-16; [`map`] converts them to the character offsets
//! GtkTextIter and `Tab::select_match` use. The tag and mark drawing lives in
//! `window.rs`, where the buffer and view are.

use gdk_pixbuf::prelude::*;
use gt_core::lsp::position::utf16_range_to_chars;
use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString};
use sourceview5::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    pub fn from_lsp(severity: Option<DiagnosticSeverity>) -> Self {
        if severity == Some(DiagnosticSeverity::ERROR) {
            Self::Error
        } else if severity == Some(DiagnosticSeverity::WARNING) {
            Self::Warning
        } else if severity == Some(DiagnosticSeverity::HINT) {
            Self::Hint
        } else {
            Self::Info
        }
    }

    /// The severity's name, for the Problems row's tooltip and the log.
    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }

    /// The GtkSourceView mark category. Each view registers one attribute set
    /// per category; the name is also what `remove_source_marks` clears.
    pub fn category(self) -> &'static str {
        match self {
            Self::Error => "gl-diag-error",
            Self::Warning => "gl-diag-warning",
            Self::Info => "gl-diag-info",
            Self::Hint => "gl-diag-hint",
        }
    }

    pub fn all() -> [Self; 4] {
        [Self::Error, Self::Warning, Self::Info, Self::Hint]
    }
}

/// One diagnostic mapped to the buffer's current text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiDiagnostic {
    pub severity: Severity,
    /// Zero-based line and character offsets, the units `select_match` takes.
    pub line: u32,
    pub start: u32,
    pub end: u32,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
    pub unnecessary: bool,
    pub deprecated: bool,
}

impl UiDiagnostic {
    /// The squiggle's tooltip: the message, then source and code on a second
    /// line.
    pub fn tooltip(&self) -> String {
        let mut tooltip = self.message.clone();
        let mut origin = Vec::new();
        if let Some(source) = &self.source {
            origin.push(source.clone());
        }
        if let Some(code) = &self.code {
            origin.push(code.clone());
        }
        if !origin.is_empty() {
            tooltip.push('\n');
            tooltip.push_str(&origin.join(" "));
        }
        tooltip
    }

    /// The Problems row's text: the message with runs of whitespace folded.
    pub fn problem_message(&self) -> String {
        trim_message(&self.message)
    }
}

/// What the Problems page's filter shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProblemFilter {
    Errors,
    Warnings,
    #[default]
    All,
}

impl ProblemFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Errors => "Errors",
            Self::Warnings => "Warnings",
            Self::All => "All",
        }
    }

    pub fn accepts(self, severity: Severity) -> bool {
        match self {
            Self::Errors => severity == Severity::Error,
            Self::Warnings => severity == Severity::Warning,
            Self::All => true,
        }
    }
}

/// One file's rows in the Problems page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemFile {
    pub path: std::path::PathBuf,
    /// The project-relative path, or the full path outside the project.
    pub label: String,
    pub entries: Vec<UiDiagnostic>,
}

/// Map one LSP diagnostic onto `buffer`'s current text. A line past the end
/// clamps to the last line; a zero-width range is widened by one character so
/// the squiggle and the mark are visible.
pub fn map(buffer: &sourceview5::Buffer, diagnostic: &Diagnostic) -> Option<UiDiagnostic> {
    let last_line = buffer.line_count().saturating_sub(1).max(0);
    let line = diagnostic.range.start.line.min(last_line as u32);
    let start_iter = buffer.iter_at_line(line as i32)?;
    let mut end_iter = start_iter;
    // On a blank line this would go on to the end of the next one.
    if !end_iter.ends_line() {
        end_iter.forward_to_line_end();
    }
    let line_text = buffer.text(&start_iter, &end_iter, false);
    let length = line_text.chars().count();
    let end_line = diagnostic.range.end.line;
    let (start, end) = if end_line > diagnostic.range.start.line {
        // A multi-line diagnostic is underlined to the end of its first line;
        // the Problems row still opens at the first character.
        (
            utf16_range_to_chars(&line_text, diagnostic.range.start.character, length as u32).0,
            length,
        )
    } else {
        utf16_range_to_chars(
            &line_text,
            diagnostic.range.start.character,
            diagnostic.range.end.character,
        )
    };
    let start = start.min(length);
    let end = end.max(start).min(length);
    let end = if start == end && length > 0 {
        (start + 1).min(length)
    } else {
        end
    };
    let tags = &diagnostic.tags;
    Some(UiDiagnostic {
        severity: Severity::from_lsp(diagnostic.severity),
        line,
        start: start as u32,
        end: end as u32,
        message: diagnostic.message.clone(),
        source: diagnostic.source.clone(),
        code: diagnostic.code.as_ref().map(|code| match code {
            NumberOrString::Number(number) => number.to_string(),
            NumberOrString::String(text) => text.clone(),
        }),
        unnecessary: tags
            .as_ref()
            .is_some_and(|tags| tags.contains(&DiagnosticTag::UNNECESSARY)),
        deprecated: tags
            .as_ref()
            .is_some_and(|tags| tags.contains(&DiagnosticTag::DEPRECATED)),
    })
}

/// One gutter mark per line: the most severe diagnostic on it. `Severity`
/// orders `Error < Warning < Info < Hint`, so the minimum is the most severe.
/// A tie keeps the first diagnostic, which also supplies the mark's tooltip.
pub fn most_severe_per_line(
    diagnostics: &[UiDiagnostic],
) -> std::collections::BTreeMap<u32, &UiDiagnostic> {
    let mut marks: std::collections::BTreeMap<u32, &UiDiagnostic> =
        std::collections::BTreeMap::new();
    for diagnostic in diagnostics {
        match marks.get(&diagnostic.line) {
            Some(current) if current.severity <= diagnostic.severity => {}
            _ => {
                marks.insert(diagnostic.line, diagnostic);
            }
        }
    }
    marks
}

/// The gutter mark's edge in pixels: the editor's text size at `editor_zoom`,
/// rounded once to whole pixels. This is the same arithmetic as the
/// `.gl-editor` font-size rule in `look/css.rs`, so the icon never drifts from
/// the text it marks.
pub fn mark_icon_px(scale: f64, editor_zoom: f64) -> i32 {
    crate::look::tokens::scaled(crate::look::tokens::TEXT_EDITOR * editor_zoom, scale)
}

/// Fold whitespace and cut to 200 characters, the length M2b's search rows
/// use, with an ellipsis when it was longer.
pub fn trim_message(message: &str) -> String {
    let folded = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.chars().count() <= 200 {
        return folded;
    }
    let cut: String = folded.chars().take(200).collect();
    format!("{cut}…")
}

/// A severity icon as a themed rasterised SVG. GtkSourceView's mark
/// attributes take a `GdkPixbuf`, so the embedded shape is rendered through
/// gdk-pixbuf rather than passed as a `gtk::Svg` paintable.
pub fn severity_pixbuf(severity: Severity, color: &str, size: i32) -> Option<gdk_pixbuf::Pixbuf> {
    let svg = match severity {
        Severity::Error => format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"7\" fill=\"{color}\"/></svg>"
        ),
        Severity::Warning => format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><path d=\"M8 1 15 14H1z\" fill=\"{color}\"/></svg>"
        ),
        Severity::Info => format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\"/></svg>"
        ),
        Severity::Hint => format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6\" fill=\"none\" stroke=\"{color}\" stroke-width=\"1.5\" stroke-dasharray=\"1.5 2\"/></svg>"
        ),
    };
    let loader = gdk_pixbuf::PixbufLoader::with_mime_type("image/svg+xml").ok()?;
    loader.set_size(size, size);
    loader.write(svg.as_bytes()).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_folded_and_cut_at_two_hundred_characters() {
        assert_eq!(trim_message("  one\n two\tthree  "), "one two three");
        let long = "a".repeat(250);
        let cut = trim_message(&long);
        assert_eq!(cut.chars().count(), 201);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn severity_categories_are_distinct() {
        let categories: Vec<&str> = Severity::all().iter().map(|s| s.category()).collect();
        let unique: std::collections::HashSet<&str> = categories.iter().copied().collect();
        assert_eq!(unique.len(), categories.len());
        assert_eq!(
            Severity::from_lsp(Some(DiagnosticSeverity::ERROR)),
            Severity::Error
        );
        assert_eq!(Severity::from_lsp(None), Severity::Info);
    }

    #[test]
    fn the_filter_shows_only_its_severity_until_all() {
        assert!(ProblemFilter::Errors.accepts(Severity::Error));
        assert!(!ProblemFilter::Errors.accepts(Severity::Warning));
        assert!(ProblemFilter::Warnings.accepts(Severity::Warning));
        assert!(!ProblemFilter::Warnings.accepts(Severity::Hint));
        for severity in Severity::all() {
            assert!(ProblemFilter::All.accepts(severity));
        }
    }

    fn diagnostic(line: u32, severity: Severity) -> UiDiagnostic {
        UiDiagnostic {
            severity,
            line,
            start: 0,
            end: 1,
            message: format!("{} on {line}", severity.label()),
            source: None,
            code: None,
            unnecessary: false,
            deprecated: false,
        }
    }

    #[test]
    fn a_line_with_several_diagnostics_keeps_only_its_most_severe_mark() {
        let diagnostics = vec![
            diagnostic(0, Severity::Hint),
            diagnostic(0, Severity::Warning),
            diagnostic(1, Severity::Info),
            diagnostic(1, Severity::Error),
            diagnostic(2, Severity::Hint),
        ];
        let marks = most_severe_per_line(&diagnostics);
        assert_eq!(marks.len(), 3, "one mark per line");
        assert_eq!(marks[&0].severity, Severity::Warning);
        assert_eq!(marks[&1].severity, Severity::Error);
        assert_eq!(marks[&2].severity, Severity::Hint);
        // A tie keeps the first diagnostic, whose tooltip the mark shows.
        let tie = vec![
            diagnostic(3, Severity::Error),
            diagnostic(3, Severity::Error),
        ];
        assert_eq!(most_severe_per_line(&tie)[&3].message, "error on 3");
    }

    #[test]
    fn the_mark_icon_is_the_editor_text_size_at_its_zoom() {
        assert_eq!(mark_icon_px(1.0, 1.0), 16);
        assert_eq!(mark_icon_px(1.0, 1.5), 24);
        assert_eq!(mark_icon_px(2.0, 1.5), 48);
        assert_eq!(mark_icon_px(0.5, 1.0), 8);
        // The same arithmetic as the editor's font-size rule.
        assert_eq!(mark_icon_px(1.5, 1.25), 30);
    }

    #[test]
    fn the_tooltip_has_the_message_then_its_origin() {
        let diagnostic = UiDiagnostic {
            severity: Severity::Error,
            line: 2,
            start: 1,
            end: 4,
            message: "mismatched types".to_string(),
            source: Some("rust-analyzer".to_string()),
            code: Some("E0308".to_string()),
            unnecessary: false,
            deprecated: false,
        };
        assert_eq!(
            diagnostic.tooltip(),
            "mismatched types\nrust-analyzer E0308"
        );
    }

    #[test]
    fn every_severity_has_an_icon() {
        for severity in Severity::all() {
            assert!(
                severity_pixbuf(severity, "#cc0000", 16).is_some(),
                "{severity:?}"
            );
        }
    }

    #[gtk::test]
    fn a_source_mark_is_created_in_a_source_buffer() {
        let buffer = sourceview5::Buffer::new(None);
        buffer.set_text("one\ntwo");
        let iter = buffer.start_iter();
        let mark = buffer.create_source_mark(Some("test"), "gl-diag-error", &iter);
        assert_eq!(mark.category(), "gl-diag-error");
    }

    #[gtk::test]
    fn lsp_ranges_become_character_offsets_after_multibyte_text() {
        let buffer = sourceview5::Buffer::new(None);
        buffer.set_text("café ERR\n你好 WARN\nplain");
        let error = Diagnostic::new_simple(
            lsp_types::Range::new(
                lsp_types::Position::new(0, 5),
                lsp_types::Position::new(0, 8),
            ),
            "first".to_string(),
        );
        let mapped = map(&buffer, &error).expect("an error");
        assert_eq!((mapped.line, mapped.start, mapped.end), (0, 5, 8));

        let warning = Diagnostic::new_simple(
            lsp_types::Range::new(
                lsp_types::Position::new(1, 3),
                lsp_types::Position::new(1, 7),
            ),
            "second".to_string(),
        );
        let mapped = map(&buffer, &warning).expect("a warning");
        assert_eq!((mapped.line, mapped.start, mapped.end), (1, 3, 7));

        // A zero-width range grows by one character; a line past the end
        // clamps to the last line.
        let empty = Diagnostic::new_simple(
            lsp_types::Range::new(
                lsp_types::Position::new(99, 0),
                lsp_types::Position::new(99, 0),
            ),
            "third".to_string(),
        );
        let mapped = map(&buffer, &empty).expect("a clamped diagnostic");
        assert_eq!(mapped.line, 2);
        assert_eq!(mapped.end, mapped.start + 1);

        let multi = Diagnostic::new_simple(
            lsp_types::Range::new(
                lsp_types::Position::new(0, 0),
                lsp_types::Position::new(1, 2),
            ),
            "across lines".to_string(),
        );
        let mapped = map(&buffer, &multi).expect("a multi-line diagnostic");
        assert_eq!(mapped.line, 0);
        assert_eq!(mapped.start, 0);
        assert_eq!(mapped.end, 8, "the end of café ERR");
    }
}
