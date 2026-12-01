// SPDX-License-Identifier: GPL-3.0-or-later
//! Ranking a project's paths for quick open.
//!
//! The fuzzy score and the matched positions are `nucleo-matcher`'s, the
//! matcher Helix uses (MPL-2.0). The UI never names the crate: it asks for
//! [`rank`] and gets paths, scores and character positions.
//!
//! Ties go to a match in the file name over one only in the folders, then the
//! shorter path, then natural alphabetical order. A file open in a tab, and
//! then a recently opened one, gets a small boost.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::Path;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// How many ranked paths the popup asks for.
pub const LIMIT: usize = 200;

/// A boost that stays small beside nucleo's scores, which are commonly 30–300
/// for a short query.
const OPEN_BOOST: u32 = 20;
const RECENT_BOOST: u32 = 10;

/// One path to rank, with the two hints the window knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    /// The project-relative path, with `/` separators, as the walker sends it.
    pub path: String,
    /// The file is open in a tab.
    pub open: bool,
    /// The file is in the recent list.
    pub recent: bool,
}

/// One result. `positions` are character indices into `path`, the ones the
/// popup draws in bold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranked {
    pub path: String,
    pub score: u32,
    /// Any part of the query matches the file name itself.
    pub name_hit: bool,
    /// The path's length in characters, for the shorter-path tie-break.
    pub length: u32,
    /// The character index where the file name starts.
    pub name_start: u32,
    /// Matched character indices, sorted and unique.
    pub positions: Vec<u32>,
}

impl Ranked {
    /// The file name alone.
    pub fn name(&self) -> &str {
        &self.path[byte_offset(&self.path, self.name_start)..]
    }

    /// The folder part, without the trailing slash; empty at the root.
    pub fn folder(&self) -> &str {
        if self.name_start == 0 {
            return "";
        }
        let end = byte_offset(&self.path, self.name_start).saturating_sub(1);
        &self.path[..end]
    }
}

/// The four fields the tie-breaks need, borrowed from a candidate.
#[derive(Clone, Copy)]
struct Key<'a> {
    score: u32,
    name_hit: bool,
    length: u32,
    path: &'a str,
}

/// Rank `candidates` against `query` and return at most `limit` of them, best
/// first. An empty query ranks every path by hint, then length, then name.
pub fn rank(query: &str, candidates: &[Candidate], limit: usize) -> Vec<Ranked> {
    rank_each(
        query,
        candidates
            .iter()
            .map(|candidate| (candidate.path.as_str(), candidate.open, candidate.recent)),
        limit,
    )
}

/// Rank plain paths with the window's open-tab and recent-file sets. This is
/// the form the popup uses, so a 100,000-path project needs no `Candidate`
/// vector on every keystroke.
pub fn rank_paths(
    query: &str,
    paths: &[String],
    open: &HashSet<String>,
    recent: &HashSet<String>,
    limit: usize,
) -> Vec<Ranked> {
    rank_each(
        query,
        paths
            .iter()
            .map(|path| (path.as_str(), open.contains(path), recent.contains(path))),
        limit,
    )
}

fn rank_each<'a>(
    query: &str,
    items: impl Iterator<Item = (&'a str, bool, bool)>,
    limit: usize,
) -> Vec<Ranked> {
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buffer = Vec::new();
    let mut scored: Vec<(Key<'a>, &'a str)> = Vec::new();

    for (path, open, recent) in items {
        let Some(base) = pattern.score(Utf32Str::new(path, &mut buffer), &mut matcher) else {
            continue;
        };
        let name_start = file_name_start(path);
        let name = &path[byte_offset(path, name_start)..];
        let name_hit = pattern
            .score(Utf32Str::new(name, &mut buffer), &mut matcher)
            .is_some();
        let boost = match (open, recent) {
            (true, _) => OPEN_BOOST,
            (false, true) => RECENT_BOOST,
            (false, false) => 0,
        };
        scored.push((
            Key {
                score: base + boost,
                name_hit,
                length: path.chars().count() as u32,
                path,
            },
            path,
        ));
    }

    scored.sort_by(|left, right| compare(&left.0, &right.0));

    scored
        .into_iter()
        .take(limit)
        .map(|(key, path)| {
            let mut positions = Vec::new();
            if !query.trim().is_empty() {
                let _ = pattern.indices(
                    Utf32Str::new(path, &mut buffer),
                    &mut matcher,
                    &mut positions,
                );
                positions.sort_unstable();
                positions.dedup();
            }
            Ranked {
                path: path.to_string(),
                score: key.score,
                name_hit: key.name_hit,
                length: key.length,
                name_start: file_name_start(path),
                positions,
            }
        })
        .collect()
}

/// Score order: higher score, then a file-name hit, then shorter, then
/// natural alphabetical. Split out so the tie-breaks are unit-tested directly.
fn compare(left: &Key<'_>, right: &Key<'_>) -> Ordering {
    right
        .score
        .cmp(&left.score)
        .then_with(|| right.name_hit.cmp(&left.name_hit))
        .then_with(|| left.length.cmp(&right.length))
        .then_with(|| crate::project::compare_names(left.path, right.path))
}

/// The character index where the file name starts.
pub fn file_name_start(path: &str) -> u32 {
    match path.rfind('/') {
        Some(byte) => path[..byte].chars().count() as u32 + 1,
        None => 0,
    }
}

fn byte_offset(path: &str, character: u32) -> usize {
    path.char_indices()
        .nth(character as usize)
        .map(|(offset, _)| offset)
        .unwrap_or(path.len())
}

/// Split a quick-open query into a path and an optional 1-based line and
/// column, reusing the command line's rules (`name:42`, `name:42:7`). `exists`
/// decides whether the whole text is really a path containing a colon.
pub fn split_query(
    query: &str,
    exists: impl Fn(&Path) -> bool,
) -> (String, Option<u32>, Option<u32>) {
    let argument = std::ffi::OsString::from(query);
    match crate::cli::split_position(&argument, &exists) {
        Ok((path, line, column)) => (path.to_string_lossy().into_owned(), line, column),
        Err(_) => (query.to_string(), None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(path: &str) -> Candidate {
        Candidate {
            path: path.to_string(),
            open: false,
            recent: false,
        }
    }

    fn key(path: &str, score: u32, name_hit: bool, length: u32) -> Key<'_> {
        Key {
            score,
            name_hit,
            length,
            path,
        }
    }

    #[test]
    fn main_ranks_src_main_above_docs_maintenance() {
        let candidates = [
            candidate("docs/maintenance.md"),
            candidate("src/main.rs"),
            candidate("README.md"),
        ];
        let ranked = rank("main", &candidates, LIMIT);
        assert_eq!(ranked[0].path, "src/main.rs", "{ranked:?}");
        assert_eq!(ranked.len(), 2, "{ranked:?}");
        assert!(!ranked[0].positions.is_empty());
    }

    #[test]
    fn a_file_name_hit_beats_a_folder_only_hit_on_a_tie() {
        let name_hit = key("src/main.rs", 100, true, 11);
        let folder_hit = key("main/src.rs", 100, false, 11);
        assert_eq!(compare(&name_hit, &folder_hit), Ordering::Less);
    }

    #[test]
    fn a_shorter_path_comes_before_a_longer_one() {
        let short = key("a/main.rs", 100, true, 9);
        let long = key("very/deep/main.rs", 100, true, 18);
        assert_eq!(compare(&short, &long), Ordering::Less);
    }

    #[test]
    fn equal_paths_fall_back_to_alphabetical_order() {
        let left = key("a/main.rs", 100, true, 9);
        let right = key("b/main.rs", 100, true, 9);
        assert_eq!(compare(&left, &right), Ordering::Less);
    }

    #[test]
    fn an_open_tab_gets_the_small_boost_and_goes_first() {
        let mut open = candidate("b/main.rs");
        open.open = true;
        let candidates = [candidate("a/main.rs"), open];
        let ranked = rank("main", &candidates, LIMIT);
        assert_eq!(ranked[0].path, "b/main.rs", "{ranked:?}");
        assert_eq!(ranked[0].score, ranked[1].score + OPEN_BOOST);
    }

    #[test]
    fn an_empty_query_lists_open_tabs_then_recents() {
        let mut open = candidate("z/zzzz.rs");
        open.open = true;
        let mut recent = candidate("a/recent.rs");
        recent.recent = true;
        let candidates = [candidate("b/plain.rs"), recent, open];
        let ranked = rank("", &candidates, LIMIT);
        assert_eq!(ranked[0].path, "z/zzzz.rs");
        assert_eq!(ranked[1].path, "a/recent.rs");
        assert_eq!(ranked[2].path, "b/plain.rs");
        assert!(ranked.iter().all(|entry| entry.positions.is_empty()));
    }

    #[test]
    fn positions_point_at_the_matched_characters() {
        let ranked = rank("main", &[candidate("src/main.rs")], LIMIT);
        let positions: Vec<&str> = ranked[0]
            .positions
            .iter()
            .map(|index| {
                let byte = byte_offset(&ranked[0].path, *index);
                &ranked[0].path[byte..byte + 1]
            })
            .collect();
        assert_eq!(positions, ["m", "a", "i", "n"]);
        assert_eq!(ranked[0].name(), "main.rs");
        assert_eq!(ranked[0].folder(), "src");
    }

    #[test]
    fn a_query_with_a_line_and_column_is_split_like_the_command_line() {
        let (text, line, column) = split_query("src/main.rs:42:7", |_| false);
        assert_eq!(text, "src/main.rs");
        assert_eq!((line, column), (Some(42), Some(7)));
        let (text, line, column) = split_query("src/main.rs", |_| false);
        assert_eq!(text, "src/main.rs");
        assert_eq!((line, column), (None, None));
    }

    #[test]
    fn a_real_name_containing_a_colon_is_not_split() {
        let (text, line, column) = split_query("odd:12", |path| path == Path::new("odd:12"));
        assert_eq!(text, "odd:12");
        assert_eq!((line, column), (None, None));
    }
}
