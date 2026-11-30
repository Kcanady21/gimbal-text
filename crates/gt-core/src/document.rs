// SPDX-License-Identifier: GPL-3.0-or-later
//! Document naming and the word-wrap default. Pure data; no GTK.

use std::path::Path;

/// An untitled document's name. A new editor's first document is "Untitled";
/// later ones are numbered from 2, the way GNOME Text Editor does.
pub fn untitled_name(number: u32) -> String {
    if number <= 1 {
        "Untitled".to_string()
    } else {
        format!("Untitled {number}")
    }
}

/// The name a file shows in its tab: its file name, or the whole path when
/// there is no file name (for example `/`).
pub fn title_for_path(path: &Path) -> String {
    path.file_name()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Whether word wrap is on by default for a language. Prose (Markdown and
/// plain text) wraps; code does not. M1b's config can override this either
/// way, and `view.word-wrap` cycles auto → on → off.
pub fn word_wrap_for_language(language_id: Option<&str>) -> bool {
    matches!(language_id, None | Some("markdown") | Some("text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_documents_are_numbered_from_two() {
        assert_eq!(untitled_name(0), "Untitled");
        assert_eq!(untitled_name(1), "Untitled");
        assert_eq!(untitled_name(2), "Untitled 2");
        assert_eq!(untitled_name(12), "Untitled 12");
    }

    #[test]
    fn a_path_shows_its_file_name_or_the_whole_path() {
        assert_eq!(title_for_path(Path::new("/tmp/notes/today.md")), "today.md");
        assert_eq!(title_for_path(Path::new("/")), "/");
    }

    #[test]
    fn prose_wraps_and_code_does_not() {
        assert!(word_wrap_for_language(None));
        assert!(word_wrap_for_language(Some("markdown")));
        assert!(word_wrap_for_language(Some("text")));
        assert!(!word_wrap_for_language(Some("rust")));
        assert!(!word_wrap_for_language(Some("json")));
    }
}
