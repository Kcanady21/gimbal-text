// SPDX-License-Identifier: GPL-3.0-or-later
//! Project-wide search for find in files.
//!
//! The engine is ripgrep's: `grep-searcher` reads and reports matching lines,
//! `grep-regex` compiles them with Rust's `regex`. The walk is the same one
//! quick open uses, so `.gitignore` and Show Ignored Files behave the same.
//!
//! A search runs on its own thread and streams one [`SearchEvent::File`] per
//! matching file. Open tabs with unsaved edits are searched from the text the
//! window passes in `overrides`, never from disk, so a row's line and offsets
//! always match what the tab shows.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grep_matcher::{Captures as CapturesTrait, Matcher as MatcherTrait};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkFinish, SinkMatch};

/// The search stops after this many matches and says the results were cut
/// short.
pub const MAX_MATCHES: usize = 10_000;

/// Files larger than this are skipped and counted.
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The search page's three toggles, plus the project's Show Ignored Files
/// setting. They are deliberately separate from the find bar's own
/// `SearchPrefs` in `gt-ui`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    /// Interpret the query as Rust `regex` syntax.
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// Include files that `.gitignore` hides.
    pub show_ignored: bool,
}

/// One match on one line. `start` and `end` are character offsets into `text`,
/// which is what GtkTextIter uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// 1-based.
    pub line: u32,
    pub text: String,
    pub start: u32,
    pub end: u32,
}

/// How much of the line is shown before a match, in characters. A match that
/// starts past this small context is trimmed into a window even on a short
/// line, so the default 348 px panel always shows the hit (M2b2).
pub const SHOWN_BEFORE: usize = 8;
/// The most a search row shows, in characters.
pub const SHOWN_MAX: usize = 200;
/// The most of a line the row's tooltip shows, in characters.
pub const TOOLTIP_MAX: usize = 1_000;

/// A search row's line, trimmed to a readable window around its match.
/// `start` and `end` are character offsets into `text`; the match's original
/// offsets stay with [`Match`] for opening the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownLine {
    pub text: String,
    pub start: u32,
    pub end: u32,
}

/// Trim a long line to a window around its match: drop the leading
/// indentation, start about [`SHOWN_BEFORE`] characters before the match with
/// a leading `…`, and stop at [`SHOWN_MAX`] characters. Short lines are shown
/// whole, without an ellipsis. The returned offsets are character offsets into
/// the returned text and never split a character.
pub fn shown_line(text: &str, start: u32, end: u32) -> ShownLine {
    let chars: Vec<char> = text.chars().collect();
    let length = chars.len();
    let start = (start as usize).min(length);
    let end = (end as usize).clamp(start, length);
    let indent = chars
        .iter()
        .take_while(|character| character.is_whitespace())
        .count();
    let first = indent.min(start);
    // Trim whenever the match starts more than the small context past the
    // first shown character, whatever the line's length. A short line whose
    // match sits far along it gets the same window as a long line.
    let context_start = start.saturating_sub(SHOWN_BEFORE).max(indent);
    let from = if context_start >= start {
        first
    } else {
        context_start
    };
    let to = (from + SHOWN_MAX).min(length);
    let ellipsis = from > first;
    let shift = if ellipsis { 1 } else { 0 };
    let mut shown = String::with_capacity(to - from + shift);
    if ellipsis {
        shown.push('…');
    }
    shown.extend(chars[from..to].iter());
    let shown_length = (to - from + shift) as u32;
    let adjust =
        |offset: usize| (offset.saturating_sub(from) as u32 + shift as u32).min(shown_length);
    ShownLine {
        text: shown,
        start: adjust(start),
        end: adjust(end),
    }
}

/// Cut a line for a row's tooltip at [`TOOLTIP_MAX`] characters.
pub fn tooltip_line(text: &str) -> String {
    text.chars().take(TOOLTIP_MAX).collect()
}

/// Convert a character range into the byte range that Pango attributes use.
/// Both ends are clamped to the text, and a character is never split.
pub fn char_range_to_bytes(text: &str, start: u32, end: u32) -> (u32, u32) {
    let chars = text.chars().count() as u32;
    let start = start.min(chars);
    let end = end.min(chars).max(start);
    let byte_at = |index: u32| -> u32 {
        if index >= chars {
            return text.len() as u32;
        }
        text.char_indices()
            .nth(index as usize)
            .map(|(byte, _)| byte as u32)
            .unwrap_or(text.len() as u32)
    };
    (byte_at(start), byte_at(end))
}

/// One replacement, as a character range in the text that was searched.
/// Edits are returned in ascending order; the caller applies them from the
/// end backwards so an earlier edit's offsets stay valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaceEdit {
    /// The first replaced character.
    pub start: u32,
    /// The first character after the replaced range.
    pub end: u32,
    /// The text that takes the range's place.
    pub text: String,
}

/// Replace every match of `query` in `text`, or only the matches that lie
/// inside one of `only` (character ranges in `text`).
///
/// The matcher is the search's own: the same Rust `regex` syntax, case and
/// whole-word options, and fixed-string mode when `regex` is off. A match never
/// spans a newline, the same as find in files: the matcher treats `\n` as the
/// line terminator, so `.` and `\s` do not cross a line.
///
/// With `regex` on, `replacement` expands Rust regex captures: `$1`, `${name}`,
/// `$name` and `$$` for a literal `$`. With a literal search, `replacement` is
/// used exactly as typed, so `$` is literal.
///
/// Returns the new text, the edits in ascending character order, and the number
/// of replacements. An invalid pattern replaces nothing.
pub fn replace_in_text(
    text: &str,
    query: &str,
    options: SearchOptions,
    replacement: &str,
    only: Option<&[std::ops::Range<u32>]>,
) -> (String, Vec<ReplaceEdit>, usize) {
    if query.trim().is_empty() {
        return (text.to_string(), Vec::new(), 0);
    }
    let matcher = match builder(options)
        .multi_line(true)
        .line_terminator(Some(b'\n'))
        .build(query)
    {
        Ok(matcher) => matcher,
        Err(_) => return (text.to_string(), Vec::new(), 0),
    };
    let mut caps = match matcher.new_captures() {
        Ok(caps) => caps,
        Err(_) => return (text.to_string(), Vec::new(), 0),
    };
    // (character start, character end, byte start, byte end, new text)
    let mut raw: Vec<(u32, u32, usize, usize, String)> = Vec::new();
    let collected = matcher.captures_iter(text.as_bytes(), &mut caps, |caps| {
        let Some(found) = caps.get(0) else {
            return true;
        };
        let (byte_start, byte_end) = (found.start(), found.end());
        let start = char_offset_in_text(text, byte_start);
        let end = char_offset_in_text(text, byte_end);
        if let Some(only) = only
            && !only
                .iter()
                .any(|range| range.start <= start && end <= range.end)
        {
            return true;
        }
        let new_text = if options.regex {
            expand_replacement(text, replacement, caps, &matcher)
        } else {
            replacement.to_string()
        };
        raw.push((start, end, byte_start, byte_end, new_text));
        true
    });
    if collected.is_err() || raw.is_empty() {
        return (text.to_string(), Vec::new(), 0);
    }

    // Apply from the end backwards: the byte offsets of the earlier edits are
    // still valid after a later edit changes the text after them.
    let mut replaced = text.to_string();
    for (_, _, byte_start, byte_end, new_text) in raw.iter().rev() {
        replaced.replace_range(*byte_start..*byte_end, new_text);
    }
    let edits: Vec<ReplaceEdit> = raw
        .into_iter()
        .map(|(start, end, _, _, text)| ReplaceEdit { start, end, text })
        .collect();
    let count = edits.len();
    (replaced, edits, count)
}

/// Where a cursor at `cursor` (a character offset in the text before the
/// edits) lands after `edits` are applied. A cursor inside a replaced range
/// goes to the end of the replacement; a cursor after one shifts with it.
pub fn cursor_after_edits(edits: &[ReplaceEdit], cursor: u32) -> u32 {
    let mut cursor = i64::from(cursor);
    for edit in edits {
        let start = i64::from(edit.start);
        let end = i64::from(edit.end);
        if cursor <= start {
            break;
        }
        let new_length = edit.text.chars().count() as i64;
        if cursor >= end {
            cursor += new_length - (end - start);
        } else {
            cursor = start + new_length;
        }
    }
    cursor.max(0) as u32
}

fn char_offset_in_text(text: &str, byte: usize) -> u32 {
    text.get(..byte.min(text.len()))
        .map(|prefix| prefix.chars().count() as u32)
        .unwrap_or_else(|| text.chars().count() as u32)
}

/// Expand a regex replacement against one match's captures. A group that did
/// not participate, or a name that does not exist, expands to nothing, the
/// same as Rust's `regex` crate.
fn expand_replacement(
    text: &str,
    replacement: &str,
    caps: &grep_regex::RegexCaptures,
    matcher: &grep_regex::RegexMatcher,
) -> String {
    let mut out = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '$' {
            out.push(character);
            continue;
        }
        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                out.push('$');
            }
            Some('{') => {
                chars.next();
                let mut name = String::new();
                let mut closed = false;
                for character in chars.by_ref() {
                    if character == '}' {
                        closed = true;
                        break;
                    }
                    name.push(character);
                }
                if !closed {
                    out.push_str("${");
                    out.push_str(&name);
                    continue;
                }
                push_capture(&mut out, text, caps, matcher, &name);
            }
            Some('0'..='9') => {
                let mut digits = String::new();
                while let Some(digit) = chars.peek().copied() {
                    if !digit.is_ascii_digit() {
                        break;
                    }
                    digits.push(digit);
                    chars.next();
                }
                push_capture(&mut out, text, caps, matcher, &digits);
            }
            Some(character) if is_capture_name_start(character) => {
                let mut name = String::new();
                while let Some(character) = chars.peek().copied() {
                    if !is_capture_name_char(character) {
                        break;
                    }
                    name.push(character);
                    chars.next();
                }
                push_capture(&mut out, text, caps, matcher, &name);
            }
            _ => out.push('$'),
        }
    }
    out
}

fn push_capture(
    out: &mut String,
    text: &str,
    caps: &grep_regex::RegexCaptures,
    matcher: &grep_regex::RegexMatcher,
    name: &str,
) {
    let index = if let Ok(index) = name.parse::<usize>() {
        Some(index)
    } else {
        matcher.capture_index(name)
    };
    if let Some(index) = index
        && let Some(found) = caps.get(index)
        && let Some(slice) = text.get(found.start()..found.end())
    {
        out.push_str(slice);
    }
}

fn is_capture_name_start(character: char) -> bool {
    character == '_' || character.is_alphabetic()
}

fn is_capture_name_char(character: char) -> bool {
    character == '_' || character.is_alphanumeric()
}

/// Every match in one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatches {
    /// The absolute path.
    pub path: PathBuf,
    /// The path as the sidebar shows it, with `/` separators.
    pub relative: String,
    pub matches: Vec<Match>,
}

/// The totals for one search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchReport {
    pub matches: usize,
    pub files: usize,
    pub skipped_binary: usize,
    pub skipped_large: usize,
    pub skipped_unreadable: usize,
    /// The search stopped at [`MAX_MATCHES`].
    pub truncated: bool,
    /// The walk stopped at [`crate::walk::MAX_FILES`]; later files were not
    /// searched.
    pub walk_truncated: bool,
    /// The caller cancelled the search.
    pub cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchEvent {
    File(FileMatches),
    Failed(String),
    Done(SearchReport),
}

/// A search running on its own thread. Dropping it cancels the thread.
pub struct Search {
    receiver: async_channel::Receiver<SearchEvent>,
    cancel: Arc<AtomicBool>,
}

impl Search {
    pub fn receiver(&self) -> &async_channel::Receiver<SearchEvent> {
        &self.receiver
    }

    /// Stop the search after the file it is on. Safe to call twice.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Start searching `root` for `query`. `overrides` maps absolute paths to the
/// text to search instead of the file on disk (the window's modified tabs).
pub fn spawn(
    root: &Path,
    query: &str,
    options: SearchOptions,
    overrides: HashMap<PathBuf, String>,
) -> Search {
    let (sender, receiver) = async_channel::unbounded();
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = cancel.clone();
    let root = root.to_path_buf();
    let query = query.to_string();
    if query.trim().is_empty() {
        let _ = sender.send_blocking(SearchEvent::Done(SearchReport::default()));
        return Search { receiver, cancel };
    }
    let spawned = std::thread::Builder::new()
        .name("gt-search".to_string())
        .spawn(move || {
            search_with(&root, &query, options, overrides, &thread_cancel, |event| {
                sender.send_blocking(event).is_ok()
            });
        });
    if spawned.is_err() {
        // No `Done` is sent; the UI closes the stream on the empty channel.
    }
    Search { receiver, cancel }
}

/// The search loop, split out so tests can run it without a thread.
fn search_with(
    root: &Path,
    query: &str,
    options: SearchOptions,
    overrides: HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    sink: impl FnMut(SearchEvent) -> bool,
) {
    search_with_limit(
        root,
        query,
        options,
        overrides,
        cancel,
        crate::walk::MAX_FILES,
        sink,
    );
}

fn search_with_limit(
    root: &Path,
    query: &str,
    options: SearchOptions,
    overrides: HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    max_files: usize,
    mut sink: impl FnMut(SearchEvent) -> bool,
) {
    let matcher = match builder(options).build(query) {
        Ok(matcher) => matcher,
        Err(error) => {
            sink(SearchEvent::Failed(error.to_string()));
            sink(SearchEvent::Done(SearchReport::default()));
            return;
        }
    };
    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(0))
        .line_number(true)
        .build();
    let mut report = SearchReport::default();
    let mut overrides = Some(overrides);
    let mut walked = 0usize;

    let walker = crate::walk::builder(root, options.show_ignored);
    for entry in walker.build() {
        if report.truncated || report.cancelled || report.walk_truncated {
            break;
        }
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        if entry.depth() == 0 || entry.file_type().is_some_and(|kind| kind.is_dir()) {
            continue;
        }
        if walked >= max_files {
            report.walk_truncated = true;
            break;
        }
        walked += 1;
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let path = entry.path().to_path_buf();
        let override_text = overrides.as_mut().and_then(|map| map.remove(&path));
        let collected = match override_text {
            Some(text) => search_text(
                &mut searcher,
                &matcher,
                &text,
                &path,
                relative,
                &mut report,
                cancel,
            ),
            None => {
                if entry
                    .metadata()
                    .ok()
                    .is_some_and(|metadata| metadata.len() > MAX_FILE_BYTES)
                {
                    report.skipped_large += 1;
                    continue;
                }
                search_file(
                    &mut searcher,
                    &matcher,
                    &path,
                    relative,
                    &mut report,
                    cancel,
                )
            }
        };
        if let Some(matches) = collected {
            report.files += 1;
            report.matches += matches.matches.len();
            if report.matches >= MAX_MATCHES {
                report.truncated = true;
            }
            if !sink(SearchEvent::File(matches)) {
                report.cancelled = true;
                break;
            }
        }
    }

    // A modified tab can be outside the walk (it may be ignored, or new), so
    // search whatever is left after the walk.
    if !report.truncated
        && !report.cancelled
        && let Some(overrides) = overrides
    {
        for (path, text) in overrides {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            // Find in files is project-wide; a modified tab outside the
            // project is not part of it.
            if !path.starts_with(root) {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .unwrap_or_else(|_| path.clone());
            let relative = relative.to_string_lossy().replace('\\', "/");
            if let Some(matches) = search_text(
                &mut searcher,
                &matcher,
                &text,
                &path,
                Path::new(&relative),
                &mut report,
                cancel,
            ) {
                report.files += 1;
                report.matches += matches.matches.len();
                if report.matches >= MAX_MATCHES {
                    report.truncated = true;
                }
                if !sink(SearchEvent::File(matches)) {
                    report.cancelled = true;
                    break;
                }
            }
            if report.truncated {
                break;
            }
        }
    }

    sink(SearchEvent::Done(report));
}

fn builder(options: SearchOptions) -> RegexMatcherBuilder {
    let mut builder = RegexMatcherBuilder::new();
    builder
        .case_insensitive(!options.case_sensitive)
        .word(options.whole_word)
        .fixed_strings(!options.regex)
        .multi_line(false);
    builder
}

fn search_file(
    searcher: &mut Searcher,
    matcher: &grep_regex::RegexMatcher,
    path: &Path,
    relative: &Path,
    report: &mut SearchReport,
    cancel: &AtomicBool,
) -> Option<FileMatches> {
    let mut collector = Collector::new(matcher, cancel, MAX_MATCHES - report.matches);
    let outcome = searcher.search_path(matcher, path, &mut collector);
    finish_file(outcome, collector, path, relative, report)
}

fn search_text(
    searcher: &mut Searcher,
    matcher: &grep_regex::RegexMatcher,
    text: &str,
    path: &Path,
    relative: &Path,
    report: &mut SearchReport,
    cancel: &AtomicBool,
) -> Option<FileMatches> {
    let mut collector = Collector::new(matcher, cancel, MAX_MATCHES - report.matches);
    let outcome = searcher.search_reader(matcher, Cursor::new(text.as_bytes()), &mut collector);
    finish_file(outcome, collector, path, relative, report)
}

fn finish_file(
    outcome: Result<(), std::io::Error>,
    collector: Collector<'_>,
    path: &Path,
    relative: &Path,
    report: &mut SearchReport,
) -> Option<FileMatches> {
    if collector.cancelled {
        report.cancelled = true;
        return None;
    }
    if outcome.is_err() {
        report.skipped_unreadable += 1;
        return None;
    }
    if collector.binary {
        report.skipped_binary += 1;
        return None;
    }
    if collector.stopped {
        report.truncated = true;
    }
    if collector.matches.is_empty() {
        return None;
    }
    Some(FileMatches {
        path: path.to_path_buf(),
        relative: relative.to_string_lossy().replace('\\', "/"),
        matches: collector.matches,
    })
}

/// One file's sink: it collects every submatch on each matching line, stops at
/// the shared match budget, and notices binary detection.
struct Collector<'a> {
    matcher: &'a grep_regex::RegexMatcher,
    cancel: &'a AtomicBool,
    budget: usize,
    matches: Vec<Match>,
    binary: bool,
    stopped: bool,
    cancelled: bool,
}

impl<'a> Collector<'a> {
    fn new(matcher: &'a grep_regex::RegexMatcher, cancel: &'a AtomicBool, budget: usize) -> Self {
        Self {
            matcher,
            cancel,
            budget,
            matches: Vec::new(),
            binary: false,
            stopped: false,
            cancelled: false,
        }
    }
}

impl Sink for Collector<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        if self.cancel.load(Ordering::Relaxed) {
            self.cancelled = true;
            return Ok(false);
        }
        if self.budget == 0 {
            self.stopped = true;
            return Ok(false);
        }
        let line = strip_terminator(mat.bytes());
        let text = String::from_utf8_lossy(line).into_owned();
        let line_number = mat.line_number().unwrap_or(1) as u32;
        let matcher = self.matcher;
        let mut stop = false;
        matcher
            .find_iter(line, |found| {
                if self.budget == 0 {
                    self.stopped = true;
                    stop = true;
                    return false;
                }
                self.matches.push(Match {
                    line: line_number,
                    text: text.clone(),
                    start: char_offset(line, found.start()),
                    end: char_offset(line, found.end()),
                });
                self.budget -= 1;
                true
            })
            .map_err(std::io::Error::other)?;
        if stop {
            return Ok(false);
        }
        Ok(self.budget > 0)
    }

    fn finish(&mut self, _searcher: &Searcher, finish: &SinkFinish) -> Result<(), Self::Error> {
        self.binary = finish.binary_byte_offset().is_some();
        Ok(())
    }
}

fn strip_terminator(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line)
}

/// The character offset of a byte offset inside a line.
fn char_offset(line: &[u8], byte: usize) -> u32 {
    let byte = byte.min(line.len());
    String::from_utf8_lossy(&line[..byte]).chars().count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gimbal-text-search-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn run(
        root: &Path,
        query: &str,
        options: SearchOptions,
        overrides: HashMap<PathBuf, String>,
    ) -> (Vec<FileMatches>, SearchReport) {
        run_with(root, query, options, overrides, &AtomicBool::new(false))
    }

    fn run_with(
        root: &Path,
        query: &str,
        options: SearchOptions,
        overrides: HashMap<PathBuf, String>,
        cancel: &AtomicBool,
    ) -> (Vec<FileMatches>, SearchReport) {
        let mut files = Vec::new();
        let mut report = SearchReport::default();
        search_with(root, query, options, overrides, cancel, |event| {
            match event {
                SearchEvent::File(file) => files.push(file),
                SearchEvent::Done(done) => report = done,
                SearchEvent::Failed(message) => panic!("{message}"),
            }
            true
        });
        (files, report)
    }

    #[test]
    fn a_literal_search_finds_every_match_and_its_line() {
        let root = scratch("literal");
        fs::write(root.join("a.txt"), "one two\nTWO two\n").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/b.txt"), "nothing here\n").unwrap();

        let (files, report) = run(&root, "two", SearchOptions::default(), HashMap::new());
        assert_eq!(report.matches, 3, "{report:?}");
        assert_eq!(report.files, 1, "{report:?}");
        assert_eq!(files[0].relative, "a.txt");
        let lines: Vec<(u32, u32, u32)> = files[0]
            .matches
            .iter()
            .map(|found| (found.line, found.start, found.end))
            .collect();
        assert_eq!(lines, [(1, 4, 7), (2, 0, 3), (2, 4, 7)]);
        assert_eq!(files[0].matches[1].text, "TWO two");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn case_and_whole_word_are_the_pages_toggles() {
        let root = scratch("case");
        fs::write(root.join("a.txt"), "Two two twos TWO\n").unwrap();

        let mut options = SearchOptions {
            case_sensitive: true,
            ..SearchOptions::default()
        };
        let (_, report) = run(&root, "two", options, HashMap::new());
        assert_eq!(report.matches, 2, "case {report:?}");

        options.whole_word = true;
        let (files, report) = run(&root, "two", options, HashMap::new());
        assert_eq!(report.matches, 1, "word {report:?}");
        assert_eq!(files[0].matches[0].text, "Two two twos TWO");
        assert_eq!((files[0].matches[0].start, files[0].matches[0].end), (4, 7));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_regex_query_uses_rust_regex_syntax() {
        let root = scratch("regex");
        fs::write(
            root.join("a.rs"),
            "fn one() {}\nfn two() {}\nlet three = 3;\n",
        )
        .unwrap();
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let (files, report) = run(&root, r"fn \w+\(\)", options, HashMap::new());
        assert_eq!(report.matches, 2, "{report:?}");
        assert_eq!(files[0].matches[0].line, 1);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_unsupported_pattern_is_reported_as_an_error() {
        let root = scratch("error");
        fs::write(root.join("a.txt"), "x\n").unwrap();
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let mut messages = Vec::new();
        search_with(
            &root,
            "(",
            options,
            HashMap::new(),
            &AtomicBool::new(false),
            |event| {
                if let SearchEvent::Failed(message) = event {
                    messages.push(message);
                }
                true
            },
        );
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(!messages[0].is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_modified_tab_is_searched_from_its_buffer() {
        let root = scratch("override");
        let path = root.join("a.txt");
        fs::write(&path, "on disk\n").unwrap();
        let mut overrides = HashMap::new();
        overrides.insert(path.clone(), "in the buffer\n".to_string());

        let (files, report) = run(&root, "buffer", SearchOptions::default(), overrides);
        assert_eq!(report.matches, 1, "{report:?}");
        assert_eq!(files[0].path, path);
        assert_eq!(files[0].matches[0].text, "in the buffer");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_override_for_an_ignored_file_is_still_searched() {
        let root = scratch("override-ignored");
        fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        let path = root.join("debug.log");
        fs::write(&path, "on disk\n").unwrap();
        let mut overrides = HashMap::new();
        overrides.insert(path.clone(), "in the buffer\n".to_string());

        let (files, report) = run(&root, "buffer", SearchOptions::default(), overrides);
        assert_eq!(report.matches, 1, "{report:?}");
        assert_eq!(files[0].relative, "debug.log");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_override_outside_the_project_is_not_searched() {
        let root = scratch("override-outside");
        fs::write(root.join("a.txt"), "nothing\n").unwrap();
        let outside = scratch("override-outside-file");
        let path = outside.join("b.txt");
        fs::write(&path, "on disk\n").unwrap();
        let mut overrides = HashMap::new();
        overrides.insert(path, "in the buffer\n".to_string());

        let (files, report) = run(&root, "buffer", SearchOptions::default(), overrides);
        assert_eq!(report.matches, 0, "{report:?}");
        assert!(files.is_empty());

        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn gitignore_rules_apply_and_show_ignored_lifts_them() {
        let root = scratch("ignored");
        fs::write(root.join(".gitignore"), "build/\n").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/out.txt"), "needle\n").unwrap();
        fs::write(root.join("a.txt"), "needle\n").unwrap();

        let (_, report) = run(&root, "needle", SearchOptions::default(), HashMap::new());
        assert_eq!(report.files, 1, "{report:?}");

        let options = SearchOptions {
            show_ignored: true,
            ..SearchOptions::default()
        };
        let (_, report) = run(&root, "needle", options, HashMap::new());
        assert_eq!(report.files, 2, "{report:?}");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn binary_files_are_skipped_and_counted() {
        let root = scratch("binary");
        fs::write(root.join("a.bin"), b"needle\0more\n").unwrap();
        fs::write(root.join("a.txt"), "needle\n").unwrap();
        let (files, report) = run(&root, "needle", SearchOptions::default(), HashMap::new());
        assert_eq!(report.files, 1, "{report:?}");
        assert_eq!(report.skipped_binary, 1, "{report:?}");
        assert_eq!(files[0].relative, "a.txt");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn files_over_16_mib_are_skipped_and_counted() {
        let root = scratch("large");
        let large = root.join("large.txt");
        fs::write(&large, vec![b'a'; MAX_FILE_BYTES as usize + 1]).unwrap();
        fs::write(root.join("small.txt"), "a\n").unwrap();
        let (_, report) = run(&root, "a", SearchOptions::default(), HashMap::new());
        assert_eq!(report.skipped_large, 1, "{report:?}");
        assert_eq!(report.files, 1, "{report:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_search_stops_at_ten_thousand_matches() {
        let root = scratch("cap");
        let text = "needle\n".repeat(MAX_MATCHES + 10);
        fs::write(root.join("a.txt"), text).unwrap();
        let (_, report) = run(&root, "needle", SearchOptions::default(), HashMap::new());
        assert_eq!(report.matches, MAX_MATCHES, "{report:?}");
        assert!(report.truncated, "{report:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_walk_cap_stops_the_search_and_says_so() {
        let root = scratch("walk-cap");
        fs::write(root.join("a.txt"), "needle\n").unwrap();
        fs::write(root.join("b.txt"), "needle\n").unwrap();
        let mut files = 0;
        let mut report = SearchReport::default();
        search_with_limit(
            &root,
            "needle",
            SearchOptions::default(),
            HashMap::new(),
            &AtomicBool::new(false),
            1,
            |event| {
                match event {
                    SearchEvent::File(_) => files += 1,
                    SearchEvent::Done(done) => report = done,
                    SearchEvent::Failed(message) => panic!("{message}"),
                }
                true
            },
        );
        assert_eq!(files, 1, "{report:?}");
        assert!(report.walk_truncated, "{report:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_cancelled_search_stops_and_says_so() {
        let root = scratch("cancel");
        fs::write(root.join("a.txt"), "needle\n").unwrap();
        let cancel = AtomicBool::new(true);
        let (_, report) = run_with(
            &root,
            "needle",
            SearchOptions::default(),
            HashMap::new(),
            &cancel,
        );
        assert!(report.cancelled, "{report:?}");
        assert_eq!(report.matches, 0);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn match_offsets_count_characters_not_bytes() {
        let root = scratch("chars");
        fs::write(root.join("a.txt"), "héllo wörld\n").unwrap();
        let (files, _) = run(&root, "wörld", SearchOptions::default(), HashMap::new());
        let found = &files[0].matches[0];
        assert_eq!((found.start, found.end), (6, 11));
        let matched: String = found
            .text
            .chars()
            .skip(found.start as usize)
            .take((found.end - found.start) as usize)
            .collect();
        assert_eq!(matched, "wörld");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn char_ranges_become_byte_ranges_at_multibyte_characters() {
        assert_eq!(char_range_to_bytes("main.rs", 0, 4), (0, 4));
        // é is two bytes, so the match after it starts at byte 6.
        assert_eq!(char_range_to_bytes("café needle", 5, 11), (6, 12));
        // An emoji is four bytes plus the space.
        assert_eq!(char_range_to_bytes("😀 needle", 2, 8), (5, 11));
        // Each CJK character is three bytes plus the space.
        assert_eq!(char_range_to_bytes("日本語 needle", 4, 10), (10, 16));
        // A match at the very end ends at the text's byte length.
        assert_eq!(char_range_to_bytes("abc é", 4, 5), (4, 6));
        // Clamping never splits a character.
        assert_eq!(char_range_to_bytes("aé", 0, 99), (0, 3));
        assert_eq!(char_range_to_bytes("aé", 99, 100), (3, 3));
    }

    #[test]
    fn a_short_line_is_shown_whole() {
        let shown = shown_line("let needle = 1;", 4, 10);
        assert_eq!(shown.text, "let needle = 1;");
        assert_eq!((shown.start, shown.end), (4, 10));
    }

    #[test]
    fn a_deeply_indented_line_loses_its_indentation() {
        let shown = shown_line("                needle here", 16, 22);
        assert_eq!(shown.text, "needle here");
        assert_eq!((shown.start, shown.end), (0, 6));
    }

    #[test]
    fn a_match_far_along_a_long_line_gets_a_window_around_it() {
        let text = format!("{}{}{}", "a".repeat(5_000), "needle", "b".repeat(4_994));
        let shown = shown_line(&text, 5_000, 5_006);
        assert!(shown.text.starts_with('…'), "{}", shown.text);
        assert_eq!(shown.text.chars().count(), SHOWN_MAX + 1);
        assert_eq!((shown.start, shown.end), (9, 15));
        let matched: String = shown
            .text
            .chars()
            .skip(shown.start as usize)
            .take((shown.end - shown.start) as usize)
            .collect();
        assert_eq!(matched, "needle");
        let expected: String = text
            .chars()
            .skip(5_000 - SHOWN_BEFORE)
            .take(SHOWN_MAX)
            .collect();
        let without_marker: String = shown.text.chars().skip(1).collect();
        assert_eq!(without_marker, expected);
    }

    #[test]
    fn a_tooltip_line_stops_at_a_thousand_characters() {
        let line = "x".repeat(TOOLTIP_MAX + 100);
        assert_eq!(tooltip_line(&line).chars().count(), TOOLTIP_MAX);
    }

    #[test]
    fn a_match_late_on_a_short_line_gets_its_context_window() {
        let text = "prefix words here before the needle and after";
        let start = text.find("needle").unwrap() as u32;
        let shown = shown_line(text, start, start + 6);
        assert!(shown.text.starts_with('…'), "{}", shown.text);
        assert_eq!(shown.start, 9);
        assert_eq!(shown.end, 15);
        let matched: String = shown
            .text
            .chars()
            .skip(shown.start as usize)
            .take(6)
            .collect();
        assert_eq!(matched, "needle");
    }

    fn replacement(
        text: &str,
        query: &str,
        options: SearchOptions,
        replacement: &str,
    ) -> (String, Vec<ReplaceEdit>, usize) {
        replace_in_text(text, query, options, replacement, None)
    }

    #[test]
    fn a_literal_replacement_changes_every_match_and_reports_edits() {
        let (out, edits, count) = replacement("one two two", "two", SearchOptions::default(), "2");
        assert_eq!(out, "one 2 2");
        assert_eq!(count, 2);
        assert_eq!(
            edits,
            [
                ReplaceEdit {
                    start: 4,
                    end: 7,
                    text: "2".into()
                },
                ReplaceEdit {
                    start: 8,
                    end: 11,
                    text: "2".into()
                }
            ]
        );
    }

    #[test]
    fn a_literal_replacement_keeps_dollar_signs_literal() {
        let (out, _, count) = replacement("a", "a", SearchOptions::default(), "$1 and $$");
        assert_eq!(out, "$1 and $$");
        assert_eq!(count, 1);
    }

    #[test]
    fn case_sensitivity_and_whole_word_follow_the_pages_toggles() {
        let text = "Two two twos TWO";
        let insensitive = SearchOptions::default();
        let (out, _, count) = replacement(text, "two", insensitive, "x");
        assert_eq!(count, 4);
        assert_eq!(out, "x x xs x");

        let sensitive = SearchOptions {
            case_sensitive: true,
            ..SearchOptions::default()
        };
        let (out, _, count) = replacement(text, "two", sensitive, "x");
        assert_eq!(count, 2);
        assert_eq!(out, "Two x xs TWO");

        let word = SearchOptions {
            whole_word: true,
            ..SearchOptions::default()
        };
        let (out, _, count) = replacement(text, "two", word, "x");
        assert_eq!(count, 3);
        assert_eq!(out, "x x twos x");
    }

    #[test]
    fn a_regex_replacement_expands_numbered_and_named_captures() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let (out, edits, count) = replacement(
            "name: Ada\nname: Grace\n",
            r"name: (\w+)",
            options,
            "hello $1",
        );
        assert_eq!(count, 2);
        assert_eq!(out, "hello Ada\nhello Grace\n");
        assert_eq!(edits[0].text, "hello Ada");

        let (out, _, count) =
            replacement("name: Ada", r"name: (?P<who>\w+)", options, "hello ${who}");
        assert_eq!(count, 1);
        assert_eq!(out, "hello Ada");

        let (out, _, count) =
            replacement("name: Ada", r"name: (?P<who>\w+)", options, "hello $who");
        assert_eq!(count, 1);
        assert_eq!(out, "hello Ada");
    }

    #[test]
    fn a_regex_replacement_writes_one_dollar_for_each_double_dollar() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let (out, _, count) = replacement("cost 5", r"(\d+)", options, "$$$1");
        assert_eq!(count, 1);
        assert_eq!(out, "cost $5");

        let (out, _, _) = replacement("x", "x", options, "$$");
        assert_eq!(out, "$");
    }

    #[test]
    fn an_unknown_capture_expands_to_nothing() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let (out, _, _) = replacement("x", "(x)", options, "[$9][${missing}]");
        assert_eq!(out, "[][]");
    }

    #[test]
    fn an_empty_replacement_deletes_the_match() {
        let (out, edits, count) =
            replacement("keep needle here", "needle", SearchOptions::default(), "");
        assert_eq!(count, 1);
        assert_eq!(out, "keep  here");
        assert!(edits[0].text.is_empty());
    }

    #[test]
    fn multibyte_text_reports_character_offsets() {
        let (out, edits, count) =
            replacement("café needle", "needle", SearchOptions::default(), "hit");
        assert_eq!(count, 1);
        assert_eq!(out, "café hit");
        assert_eq!((edits[0].start, edits[0].end), (5, 11));
        assert_eq!(edits[0].text, "hit");
    }

    #[test]
    fn a_crlf_file_is_replaced_in_its_lf_buffer() {
        // The loader normalises CRLF to LF; the `\r` here exercises a buffer
        // that still has one, which must stay untouched.
        let (out, edits, count) =
            replacement("one\r\ntwo\r\n", "two", SearchOptions::default(), "2");
        assert_eq!(count, 1);
        assert_eq!(out, "one\r\n2\r\n");
        assert_eq!((edits[0].start, edits[0].end), (5, 8));

        let (out, _, count) = replacement("one\ntwo\n", "two", SearchOptions::default(), "2");
        assert_eq!(count, 1);
        assert_eq!(out, "one\n2\n");
    }

    #[test]
    fn anchors_match_at_line_boundaries_like_the_search() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let (out, _, count) = replacement("one\ntwo\nthree\n", r"^two$", options, "2");
        assert_eq!(count, 1);
        assert_eq!(out, "one\n2\nthree\n");

        let (out, _, count) = replacement("one\ntwo\nthree\n", r"three$", options, "3");
        assert_eq!(count, 1);
        assert_eq!(out, "one\ntwo\n3\n");
    }

    #[test]
    fn a_regex_never_matches_across_a_line() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        for (text, query) in [
            ("two\nthree", r"two\s+three"),
            ("two\nthree", r"two.three"),
            ("two\nthree", r"two\nthree"),
        ] {
            let (out, edits, count) = replacement(text, query, options, "x");
            assert_eq!(count, 0, "{query:?} matched across a line");
            assert!(edits.is_empty());
            assert_eq!(out, text);
        }
    }

    #[test]
    fn an_invalid_regex_replaces_nothing() {
        let options = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let (out, edits, count) = replacement("text", "(", options, "x");
        assert_eq!(count, 0);
        assert!(edits.is_empty());
        assert_eq!(out, "text");
    }

    #[test]
    fn only_the_given_character_ranges_are_replaced() {
        let only = 2..3u32;
        let (out, _, count) = replace_in_text(
            "a a a",
            "a",
            SearchOptions::default(),
            "X",
            Some(std::slice::from_ref(&only)),
        );
        assert_eq!(count, 1);
        assert_eq!(out, "a X a");
    }

    #[test]
    fn a_cursor_after_edits_moves_with_the_replacements() {
        let edits = [
            ReplaceEdit {
                start: 2,
                end: 5,
                text: "X".into(),
            },
            ReplaceEdit {
                start: 8,
                end: 10,
                text: "longer".into(),
            },
        ];
        assert_eq!(cursor_after_edits(&edits, 0), 0);
        assert_eq!(cursor_after_edits(&edits, 2), 2);
        assert_eq!(cursor_after_edits(&edits, 3), 3);
        assert_eq!(cursor_after_edits(&edits, 5), 3);
        assert_eq!(cursor_after_edits(&edits, 20), 22);
    }
}
