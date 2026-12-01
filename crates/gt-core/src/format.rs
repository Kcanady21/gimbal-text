// SPDX-License-Identifier: GPL-3.0-or-later
//! Line endings and the text transforms a save may apply.
//!
//! GtkSourceView detects a file's encoding and newline type on load; these
//! helpers cover the parts that are pure data (the editorconfig rules and the
//! manual encoding-reopen path) so they can be tested without GTK.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// A file's line ending, in the spelling both the config and editorconfig use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub const ALL: [Self; 3] = [Self::Lf, Self::CrLf, Self::Cr];

    /// The value `file.line-ending` accepts and `[shortcuts]`-style config
    /// would use.
    pub fn as_config(self) -> &'static str {
        match self {
            Self::Lf => "lf",
            Self::CrLf => "crlf",
            Self::Cr => "cr",
        }
    }

    /// The status bar's spelling.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }

    pub fn from_config(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "lf" => Some(Self::Lf),
            "crlf" => Some(Self::CrLf),
            "cr" => Some(Self::Cr),
            _ => None,
        }
    }

    /// The first newline in `bytes`, or LF when the file has none.
    pub fn detect(bytes: &[u8]) -> Self {
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'\n' => return Self::Lf,
                b'\r' => {
                    return if bytes.get(index + 1) == Some(&b'\n') {
                        Self::CrLf
                    } else {
                        Self::Cr
                    };
                }
                _ => index += 1,
            }
        }
        Self::Lf
    }
}

/// Whether the last byte is a newline. A file that ends in CRLF ends in LF,
/// so this answers the editorconfig `insert_final_newline` question.
pub fn has_final_newline(bytes: &[u8]) -> bool {
    matches!(bytes.last(), Some(b'\n' | b'\r'))
}

/// Whether the file on disk ends with a newline. GtkSourceView's
/// `implicit-trailing-newline` defaults to true, so the loader needs to be
/// told when the file has none; an empty file counts as no final newline so
/// saving it does not gain one.
pub fn file_has_final_newline(path: &Path) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut byte = [0_u8; 1];
    file.read_exact(&mut byte)?;
    Ok(has_final_newline(&byte))
}

/// The exact text a save writes, for the administrator path (which cannot use
/// `GtkSourceFileSaver` because the bytes go to the helper's stdin).
///
/// The buffer stores one `\n` per line. GtkSourceView's implicit trailing
/// newline is not in the buffer, so it is added here when the file had one;
/// an explicit final newline is already in `text`.
pub fn text_for_disk(text: &str, ending: LineEnding, implicit_trailing_newline: bool) -> String {
    let mut text = text.to_string();
    if implicit_trailing_newline && !text.ends_with('\n') {
        text.push('\n');
    }
    match ending {
        LineEnding::Lf => text,
        LineEnding::CrLf => text.replace('\n', "\r\n"),
        LineEnding::Cr => text.replace('\n', "\r"),
    }
}

/// GtkSourceFileLoader keeps the file's line-ending bytes in the buffer. The
/// editor and the saver want a buffer with one `\n` per line, and the saver
/// then writes the chosen ending back.
pub fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// One buffer change a save makes.
///
/// Offsets count characters from the start of the buffer, the same unit as a
/// `GtkTextBuffer` offset, so the window can turn each edit into iterators
/// without converting byte positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Remove `chars` characters starting at `offset`.
    Delete { offset: usize, chars: usize },
    /// Insert `text` at `offset`.
    Insert { offset: usize, text: String },
}

/// The edits a save should make, in buffer order. Empty when the buffer
/// already matches. Only the transforms the file's `.editorconfig` asks for
/// are described.
pub fn prepare_for_save(text: &str, trim: bool, final_newline: Option<bool>) -> Vec<Edit> {
    let mut edits = Vec::new();
    if trim {
        push_trim_edits(text, &mut edits);
    }
    if let Some(wanted) = final_newline {
        let total = text.chars().count();
        if wanted {
            // The window's buffer text excludes GtkSourceView's implicit final
            // newline, so an explicit one has to be inserted when the rule
            // wants it and the text does not already have it.
            if !text.ends_with('\n') {
                edits.push(Edit::Insert {
                    offset: total,
                    text: "\n".to_string(),
                });
            }
        } else {
            let kept = text.trim_end_matches('\n');
            let kept_chars = kept.chars().count();
            if kept_chars < total {
                edits.push(Edit::Delete {
                    offset: kept_chars,
                    chars: total - kept_chars,
                });
            }
        }
    }
    edits
}

/// A line's trailing spaces and tabs, as a deletion that leaves the line
/// ending itself alone. CRLF and a final lone CR count as the ending.
fn push_trim_edits(text: &str, edits: &mut Vec<Edit>) {
    let chars: Vec<char> = text.chars().collect();
    let mut line_start = 0;
    let mut line_end = 0;
    while line_end <= chars.len() {
        if line_end == chars.len() || chars[line_end] == '\n' {
            let mut content_end = line_end;
            if content_end > line_start && chars[content_end - 1] == '\r' {
                content_end -= 1;
            }
            let mut trim_start = content_end;
            while trim_start > line_start && matches!(chars[trim_start - 1], ' ' | '\t') {
                trim_start -= 1;
            }
            if trim_start < content_end {
                edits.push(Edit::Delete {
                    offset: trim_start,
                    chars: content_end - trim_start,
                });
            }
            line_start = line_end + 1;
        }
        line_end += 1;
    }
}

/// Apply edits to a string in memory, the way the window applies them to its
/// buffer (backwards, so earlier offsets stay valid). This keeps the edit
/// description testable without GTK.
pub fn apply_edits(text: &str, edits: &[Edit]) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for edit in edits.iter().rev() {
        match edit {
            Edit::Delete {
                offset,
                chars: count,
            } => {
                let start = (*offset).min(chars.len());
                let end = start.saturating_add(*count).min(chars.len());
                chars.drain(start..end);
            }
            Edit::Insert { offset, text } => {
                let at = (*offset).min(chars.len());
                chars.splice(at..at, text.chars());
            }
        }
    }
    chars.into_iter().collect()
}

/// Where the cursor ends up after the edits are applied backwards. It stays
/// put unless it was inside removed text; an insertion at the cursor leaves
/// the cursor before the inserted text.
pub fn cursor_after_edits(cursor: usize, edits: &[Edit]) -> usize {
    let mut cursor = cursor;
    for edit in edits.iter().rev() {
        match edit {
            Edit::Delete { offset, chars } => {
                let end = offset.saturating_add(*chars);
                if cursor > *offset && cursor <= end {
                    cursor = *offset;
                } else if cursor > end {
                    cursor -= chars;
                }
            }
            Edit::Insert { offset, text } => {
                if *offset < cursor {
                    cursor += text.chars().count();
                }
            }
        }
    }
    cursor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_round_trip_through_their_config_names() {
        for ending in LineEnding::ALL {
            assert_eq!(LineEnding::from_config(ending.as_config()), Some(ending));
        }
        assert_eq!(LineEnding::from_config(" LF "), Some(LineEnding::Lf));
        assert_eq!(LineEnding::from_config("crlf"), Some(LineEnding::CrLf));
        assert_eq!(LineEnding::from_config("cr"), Some(LineEnding::Cr));
        assert_eq!(LineEnding::from_config("native"), None);
        assert_eq!(LineEnding::Lf.label(), "LF");
        assert_eq!(LineEnding::CrLf.label(), "CRLF");
        assert_eq!(LineEnding::Cr.label(), "CR");
    }

    #[test]
    fn detection_uses_the_first_newline() {
        assert_eq!(LineEnding::detect(b"one\ntwo"), LineEnding::Lf);
        assert_eq!(LineEnding::detect(b"one\r\ntwo"), LineEnding::CrLf);
        assert_eq!(LineEnding::detect(b"one\rtwo"), LineEnding::Cr);
        assert_eq!(LineEnding::detect(b"one\rtwo\nthree"), LineEnding::Cr);
        assert_eq!(LineEnding::detect(b"no newline"), LineEnding::Lf);
        assert_eq!(LineEnding::detect(b""), LineEnding::Lf);
    }

    #[test]
    fn the_final_newline_is_the_last_byte() {
        assert!(has_final_newline(b"one\n"));
        assert!(has_final_newline(b"one\r\n"));
        assert!(has_final_newline(b"one\r"));
        assert!(!has_final_newline(b"one"));
        assert!(!has_final_newline(b""));
    }

    #[test]
    fn every_line_ending_is_normalized() {
        assert_eq!(normalize_newlines("one\ntwo\n"), "one\ntwo\n");
        assert_eq!(normalize_newlines("one\r\ntwo\r\n"), "one\ntwo\n");
        assert_eq!(normalize_newlines("one\rtwo\r"), "one\ntwo\n");
        assert_eq!(
            normalize_newlines("one\r\ntwo\rthree\n"),
            "one\ntwo\nthree\n"
        );
    }

    #[test]
    fn the_bytes_for_an_admin_save_keep_the_files_ending_and_final_newline() {
        assert_eq!(
            text_for_disk("one\ntwo", LineEnding::Lf, true),
            "one\ntwo\n"
        );
        assert_eq!(
            text_for_disk("one\ntwo\n", LineEnding::Lf, true),
            "one\ntwo\n"
        );
        assert_eq!(
            text_for_disk("one\ntwo", LineEnding::CrLf, true),
            "one\r\ntwo\r\n"
        );
        assert_eq!(
            text_for_disk("one\ntwo\n", LineEnding::Cr, false),
            "one\rtwo\r"
        );
        assert_eq!(
            text_for_disk("one\ntwo", LineEnding::CrLf, false),
            "one\r\ntwo"
        );
    }

    #[test]
    fn a_files_final_newline_is_read_from_its_last_byte() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-final-newline-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text, expected) in [
            ("lf", "one\n", true),
            ("crlf", "one\r\n", true),
            ("cr", "one\r", true),
            ("none", "one", false),
            ("empty", "", false),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            assert_eq!(file_has_final_newline(&path).unwrap(), expected, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_only_changes_text_when_a_rule_asks_for_it() {
        for (text, trim, final_newline, expected) in [
            ("one  \n", false, None, "one  \n"),
            ("one  \n", true, None, "one\n"),
            ("one\n", false, Some(false), "one"),
            ("one\n", true, Some(true), "one\n"),
            ("one\r\n", true, None, "one\r\n"),
        ] {
            let edits = prepare_for_save(text, trim, final_newline);
            assert_eq!(apply_edits(text, &edits), expected, "{text:?}");
        }
    }

    #[test]
    fn a_save_describes_no_edits_when_nothing_changes() {
        for (text, trim, final_newline) in [
            ("one\n", true, None),
            ("one", false, None),
            ("one\n", true, Some(true)),
            ("one", false, Some(false)),
            ("", true, None),
            ("one\r\n", true, None),
        ] {
            assert!(
                prepare_for_save(text, trim, final_newline).is_empty(),
                "{text:?}"
            );
        }
    }

    #[test]
    fn trimming_describes_the_spaces_and_tabs_before_each_ending() {
        for (text, expected) in [
            ("one  \ntwo\t\t\nthree \n", "one\ntwo\nthree\n"),
            ("one  \r\ntwo\t\r\n", "one\r\ntwo\r\n"),
            ("a \r", "a\r"),
            ("  \n\t\n", "\n\n"),
            ("no newline  ", "no newline"),
        ] {
            let edits = prepare_for_save(text, true, None);
            assert_eq!(apply_edits(text, &edits), expected, "{text:?}");
        }
    }

    #[test]
    fn a_last_line_of_only_whitespace_is_trimmed() {
        for (text, expected) in [
            ("one\n   ", "one\n"),
            ("one\n \t \n", "one\n\n"),
            ("   ", ""),
            ("one\r\n  ", "one\r\n"),
        ] {
            let edits = prepare_for_save(text, true, None);
            assert_eq!(apply_edits(text, &edits), expected, "{text:?}");
        }
    }

    #[test]
    fn the_final_newline_is_one_insert_or_delete_edit() {
        for (text, wanted, expected) in [
            ("one", true, "one\n"),
            ("one\n", true, "one\n"),
            ("one\n\n", true, "one\n\n"),
            ("one\n", false, "one"),
            ("one\n\n", false, "one"),
            ("one", false, "one"),
            ("one\r\n", false, "one\r"),
        ] {
            let edits = prepare_for_save(text, false, Some(wanted));
            let changed = !edits.is_empty();
            assert_eq!(apply_edits(text, &edits), expected, "{text:?}");
            if changed {
                assert_eq!(edits.len(), 1, "{text:?}");
                assert!(
                    matches!(edits[0], Edit::Insert { .. } | Edit::Delete { .. }),
                    "{text:?}"
                );
            }
        }
    }

    #[test]
    fn trim_and_final_newline_edits_combine_in_one_save() {
        for (text, wanted, expected) in [
            ("one  \n\n", false, "one"),
            ("one  ", true, "one\n"),
            ("one  \r\n", true, "one\r\n"),
            ("one\t\r\n", false, "one\r"),
            ("  ", true, "\n"),
        ] {
            let edits = prepare_for_save(text, true, Some(wanted));
            assert_eq!(apply_edits(text, &edits), expected, "{text:?}");
        }
    }

    #[test]
    fn offsets_count_characters_not_bytes() {
        let text = "héllo  \nwörld\t\n";
        let edits = prepare_for_save(text, true, None);
        assert_eq!(apply_edits(text, &edits), "héllo\nwörld\n");
        assert!(matches!(
            edits.first(),
            Some(Edit::Delete {
                offset: 5,
                chars: 2
            })
        ));
    }

    #[test]
    fn the_cursor_stays_out_of_removed_whitespace_and_keeps_its_place() {
        // "one  " -> "one\n"
        let edits = prepare_for_save("one  ", true, Some(true));
        assert_eq!(cursor_after_edits(2, &edits), 2);
        assert_eq!(cursor_after_edits(3, &edits), 3);
        assert_eq!(cursor_after_edits(4, &edits), 3);
        assert_eq!(cursor_after_edits(5, &edits), 3);

        // A cursor after a removed range shifts back with the text.
        let edits = prepare_for_save("one  \ntwo\n", true, None);
        assert_eq!(cursor_after_edits(8, &edits), 6);
    }
}
