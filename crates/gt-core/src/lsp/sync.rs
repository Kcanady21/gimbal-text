// SPDX-License-Identifier: GPL-3.0-or-later
//! Incremental document changes: the edit list GtkTextBuffer's signals give,
//! and the same edits replayed on a plain `String`.
//!
//! The replay is the test of the producer: a series of buffer edits, expressed
//! as UTF-16 ranges, must rebuild the buffer's final text exactly. The UI's
//! signals and this function therefore share one definition of an edit.

use lsp_types::{Position, Range};

use super::position::utf16_to_char;

/// One `TextDocumentContentChangeEvent` with a range: the start is where the
/// edit began in the pre-edit text, `text` is what replaced that range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub start_line: u32,
    pub start_character: u32,
    pub end_line: u32,
    pub end_character: u32,
    pub text: String,
}

impl TextEdit {
    pub fn new(
        start_line: u32,
        start_character: u32,
        end_line: u32,
        end_character: u32,
        text: impl Into<String>,
    ) -> Self {
        Self {
            start_line,
            start_character,
            end_line,
            end_character,
            text: text.into(),
        }
    }

    pub fn range(&self) -> Range {
        Range::new(
            Position::new(self.start_line, self.start_character),
            Position::new(self.end_line, self.end_character),
        )
    }

    /// The LSP JSON object for one content change.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "range": {
                "start": { "line": self.start_line, "character": self.start_character },
                "end": { "line": self.end_line, "character": self.end_character },
            },
            "rangeLength": self.range_length(),
            "text": self.text,
        })
    }

    /// The UTF-16 length of the replaced range, which LSP makes optional; a
    /// server that wants it gets the same count the client used.
    fn range_length(&self) -> u32 {
        if self.start_line == self.end_line {
            self.end_character.saturating_sub(self.start_character)
        } else {
            0
        }
    }
}

/// The byte offset just after `line`'s start. Lines are separated by `\n`;
/// the start of a line past the end is the text's end.
fn line_start(text: &str, line: u32) -> usize {
    if line == 0 {
        return 0;
    }
    let mut seen = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            seen += 1;
            if seen == line {
                return index + 1;
            }
        }
    }
    text.len()
}

fn line_text(text: &str, line: u32) -> &str {
    let start = line_start(text, line);
    let end = text[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(text.len());
    &text[start..end]
}

/// The byte offset of an LSP position in `text`.
pub fn byte_offset(text: &str, position: Position) -> usize {
    let start = line_start(text, position.line);
    let line = line_text(text, position.line);
    let characters = utf16_to_char(line, position.character);
    let offset: usize = line.chars().take(characters).map(char::len_utf8).sum();
    (start + offset).min(text.len())
}

/// Apply a sequence of edits, in the order the buffer made them. Each range
/// refers to the text as it stands after the edits before it.
pub fn apply_edits(text: &str, edits: &[TextEdit]) -> String {
    let mut current = text.to_string();
    for edit in edits {
        let start = byte_offset(
            &current,
            Position::new(edit.start_line, edit.start_character),
        );
        let end = byte_offset(&current, Position::new(edit.end_line, edit.end_character));
        let start = start.min(end).min(current.len());
        let end = end.max(start).min(current.len());
        current.replace_range(start..end, &edit.text);
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_of_ascii_edits_rebuilds_the_text() {
        let edits = vec![
            TextEdit::new(0, 5, 0, 5, "\nworld"),
            TextEdit::new(1, 0, 1, 0, "hello "),
            TextEdit::new(0, 0, 0, 0, ">> "),
            TextEdit::new(1, 5, 1, 11, ""),
        ];
        assert_eq!(
            apply_edits("hello\nworld", &edits),
            ">> hello\nhello\nworld"
        );
    }

    #[test]
    fn multibyte_text_and_emoji_keep_their_ranges() {
        // Start with "café 😀\n你好".
        let start = "café 😀\n你好";
        let edits = vec![
            // Insert after the emoji: UTF-16 column 7 (café = 4, space = 1,
            // emoji = 2).
            TextEdit::new(0, 7, 0, 7, "!"),
            // Replace 你 (one UTF-16 unit) with 世界.
            TextEdit::new(1, 0, 1, 1, "世界"),
            // Insert " café" after the first line (still UTF-16).
            TextEdit::new(0, 8, 0, 8, " café"),
        ];
        assert_eq!(apply_edits(start, &edits), "café 😀! café\n世界好");
    }

    #[test]
    fn deleting_across_lines_is_one_edit() {
        let edits = vec![TextEdit::new(0, 3, 2, 0, "")];
        assert_eq!(apply_edits("one\ntwo\nthree", &edits), "onethree");
    }

    #[test]
    fn a_position_at_the_end_of_a_line_is_before_the_newline() {
        let text = "abc\ndef";
        assert_eq!(byte_offset(text, Position::new(0, 3)), 3);
        assert_eq!(byte_offset(text, Position::new(1, 0)), 4);
        assert_eq!(byte_offset(text, Position::new(9, 9)), text.len());
    }

    #[test]
    fn a_zero_character_insert_after_an_emoji_is_one_char_later() {
        let text = "😀x";
        assert_eq!(byte_offset(text, Position::new(0, 2)), 4);
    }
}
