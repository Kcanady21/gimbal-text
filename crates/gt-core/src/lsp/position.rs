// SPDX-License-Identifier: GPL-3.0-or-later
//! Character ↔ UTF-16 conversions within one line.
//!
//! LSP positions count UTF-16 code units; GtkTextIter counts Unicode
//! characters. A character above U+FFFF is one character and two code units
//! (a surrogate pair). A position landing inside a pair rounds down to the
//! character that starts it, which is the only position GtkTextIter can name.

/// The UTF-16 column of `character` characters into `line`. A character index
/// past the line clamps to its end.
pub fn char_to_utf16(line: &str, character: usize) -> u32 {
    line.chars()
        .take(character)
        .map(|ch| if (ch as u32) > 0xFFFF { 2 } else { 1 })
        .sum()
}

/// The character index of an LSP UTF-16 column in `line`. A column past the
/// line clamps to its character count; a column inside a surrogate pair
/// rounds down to the pair's first character.
pub fn utf16_to_char(line: &str, column: u32) -> usize {
    let mut units = 0u32;
    for (index, ch) in line.chars().enumerate() {
        let width = if (ch as u32) > 0xFFFF { 2 } else { 1 };
        if units + width > column {
            return index;
        }
        units += width;
        if units == column {
            return index + 1;
        }
    }
    line.chars().count()
}

/// Both ends of an LSP range on one line, in character offsets.
pub fn utf16_range_to_chars(line: &str, start: u32, end: u32) -> (usize, usize) {
    let start = utf16_to_char(line, start);
    let end = utf16_to_char(line, end.max(start as u32));
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_is_the_same_in_both_units() {
        assert_eq!(char_to_utf16("hello", 3), 3);
        assert_eq!(utf16_to_char("hello", 3), 3);
        assert_eq!(utf16_to_char("hello", 99), 5);
        assert_eq!(char_to_utf16("hello", 99), 5);
    }

    #[test]
    fn accented_latin_is_one_unit_each() {
        let line = "café";
        assert_eq!(line.chars().count(), 4);
        assert_eq!(char_to_utf16(line, 4), 4);
        assert_eq!(utf16_to_char(line, 3), 3);
        assert_eq!(utf16_to_char(line, 4), 4);
    }

    #[test]
    fn an_emoji_is_two_units_and_one_character() {
        let line = "a😀b";
        assert_eq!(char_to_utf16(line, 0), 0);
        assert_eq!(char_to_utf16(line, 1), 1);
        assert_eq!(char_to_utf16(line, 2), 3);
        assert_eq!(char_to_utf16(line, 3), 4);
        assert_eq!(utf16_to_char(line, 1), 1);
        assert_eq!(utf16_to_char(line, 2), 1, "inside the pair rounds down");
        assert_eq!(utf16_to_char(line, 3), 2);
        assert_eq!(utf16_to_char(line, 4), 3);
    }

    #[test]
    fn cjk_is_one_unit_each() {
        let line = "你好世界";
        assert_eq!(char_to_utf16(line, 2), 2);
        assert_eq!(utf16_to_char(line, 2), 2);
        assert_eq!(utf16_range_to_chars(line, 1, 3), (1, 3));
    }

    #[test]
    fn a_range_after_an_emoji_lands_on_the_right_characters() {
        let line = "😀 ERR";
        let start = char_to_utf16(line, 2);
        let end = char_to_utf16(line, 5);
        assert_eq!((start, end), (3, 6));
        assert_eq!(utf16_range_to_chars(line, start, end), (2, 5));
    }

    #[test]
    fn an_inverted_range_does_not_go_backwards() {
        assert_eq!(utf16_range_to_chars("abc", 2, 1), (2, 2));
    }
}
