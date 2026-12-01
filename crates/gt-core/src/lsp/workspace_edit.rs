// SPDX-License-Identifier: GPL-3.0-or-later
//! Validate workspace and formatting edits before touching any editor buffer.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use lsp_types::{Location, LocationLink, OneOf, Position, Range, TextDocumentEdit, TextEdit};
use serde_json::Value;

pub const STALE_EDIT: &str = "The file changed while renaming; try again";
const MAX_FILES: usize = 100;
const INVALID_EDIT: &str = "Invalid language-server edit";

#[derive(Debug)]
pub struct FileEdit {
    pub version: Option<i32>,
    pub edits: Vec<TextEdit>,
}

/// Prefer `documentChanges` when present. Validate the entire operation list
/// before the caller opens or changes any file.
pub fn parse_workspace_edit(value: &Value) -> Result<BTreeMap<PathBuf, FileEdit>, &'static str> {
    let object = value.as_object().ok_or(INVALID_EDIT)?;
    let mut files = BTreeMap::new();
    if let Some(changes) = object
        .get("documentChanges")
        .filter(|value| !value.is_null())
    {
        for change in changes.as_array().ok_or(INVALID_EDIT)? {
            if change.get("kind").is_some() {
                return Err("The language server requested an unsupported file operation");
            }
            let edits = parse_text_edits(change.get("edits").ok_or(INVALID_EDIT)?)?;
            let change: TextDocumentEdit =
                serde_json::from_value(change.clone()).map_err(|_| INVALID_EDIT)?;
            add_file(
                &mut files,
                change.text_document.uri.as_str(),
                change.text_document.version,
                edits,
            )?;
        }
    } else if let Some(changes) = object.get("changes").filter(|value| !value.is_null()) {
        for (uri, edits) in changes.as_object().ok_or(INVALID_EDIT)? {
            let edits = parse_text_edits(edits)?;
            add_file(&mut files, uri, None, edits)?;
        }
    }
    Ok(files)
}

fn add_file(
    files: &mut BTreeMap<PathBuf, FileEdit>,
    uri: &str,
    version: Option<i32>,
    edits: Vec<TextEdit>,
) -> Result<(), &'static str> {
    let path = local_path(uri).ok_or("The language server returned a non-local file")?;
    let entry = files.entry(path).or_insert_with(|| FileEdit {
        version,
        edits: Vec::new(),
    });
    if entry.version != version {
        return Err(STALE_EDIT);
    }
    entry.edits.extend(edits);
    if files.len() > MAX_FILES {
        return Err("The language server edit touches more than 100 files");
    }
    Ok(())
}

fn parse_text_edits(value: &Value) -> Result<Vec<TextEdit>, &'static str> {
    if value
        .as_array()
        .ok_or(INVALID_EDIT)?
        .iter()
        .any(|edit| edit.get("annotationId").is_some())
    {
        return Err("The language server returned an unsupported annotated edit");
    }
    serde_json::from_value(value.clone()).map_err(|_| INVALID_EDIT)
}

/// Servers address existing local files. Reject hosts, URI fragments, queries
/// and invalid escapes before passing a path to the normal file loader.
pub fn local_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let tail = uri.strip_prefix("file:")?;
    let path = if let Some(authority) = tail.strip_prefix("//") {
        let (host, path) = authority.split_at(authority.find('/')?);
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return None;
        }
        path
    } else {
        tail
    };
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return None;
    }
    let mut input = path.bytes();
    let mut decoded = Vec::with_capacity(path.len());
    while let Some(byte) = input.next() {
        let byte = if byte == b'%' {
            let hi = char::from(input.next()?).to_digit(16)? as u8;
            let lo = char::from(input.next()?).to_digit(16)? as u8;
            hi * 16 + lo
        } else {
            byte
        };
        if byte == 0 {
            return None;
        }
        decoded.push(byte);
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub path: PathBuf,
    pub range: Range,
}

/// A Location, a list of Locations, or a list of LocationLinks. A link's
/// targetSelectionRange names the symbol while targetRange may cover its body.
pub fn locations(result: Option<&Value>) -> Vec<Target> {
    let Some(value) = result.filter(|value| !value.is_null()) else {
        return Vec::new();
    };
    let entries = value
        .as_array()
        .map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for entry in entries {
        let Ok(entry) = serde_json::from_value::<OneOf<Location, LocationLink>>(entry.clone())
        else {
            continue;
        };
        let (uri, range) = match entry {
            OneOf::Left(location) => (location.uri, location.range),
            OneOf::Right(link) => (link.target_uri, link.target_selection_range),
        };
        if let Some(path) = local_path(uri.as_str()) {
            let target = Target { path, range };
            if seen.insert(target.clone()) {
                targets.push(target);
            }
        }
    }
    targets
}

/// Compare against the version of a buffer already open when the edit
/// arrived. Closed files can be loaded from disk for either edit encoding.
pub fn check_version(
    expected: Option<i32>,
    open: Option<(Option<i32>, bool)>,
) -> Result<(), &'static str> {
    if let (Some(expected), Some((version, pending))) = (expected, open)
        && (version != Some(expected) || pending)
    {
        return Err(STALE_EDIT);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct BufferEdit {
    pub start: i32,
    pub end: i32,
    pub text: String,
}

/// Resolve UTF-16 ranges against one normalized snapshot. Validate bounds and
/// overlaps first, then return changes in reverse application order. Equal
/// position insertions retain the server's order in the resulting buffer.
pub fn buffer_edits(text: &str, edits: &[TextEdit]) -> Result<Vec<BufferEdit>, &'static str> {
    let mut lines = Vec::new();
    let (mut byte, mut chars) = (0, 0);
    for line in text.split('\n') {
        lines.push((line, byte, chars));
        byte += line.len() + 1;
        chars += line.chars().count() + 1;
    }
    let offset = |position: Position| {
        let &(line, byte, chars) = lines.get(position.line as usize).ok_or(INVALID_EDIT)?;
        let mut units = 0;
        for (index, (column, ch)) in line.char_indices().enumerate() {
            if units == position.character {
                return Ok((byte + column, (chars + index) as i32));
            }
            units += ch.len_utf16() as u32;
            if units > position.character {
                return Err(INVALID_EDIT);
            }
        }
        if units == position.character {
            Ok((byte + line.len(), (chars + line.chars().count()) as i32))
        } else {
            Err(INVALID_EDIT)
        }
    };
    let mut resolved = Vec::with_capacity(edits.len());
    for edit in edits {
        let (start_byte, start) = offset(edit.range.start)?;
        let (end_byte, end) = offset(edit.range.end)?;
        if start > end || edit.new_text.contains('\0') {
            return Err(INVALID_EDIT);
        }
        let replacement = crate::format::normalize_newlines(&edit.new_text);
        let changed = text[start_byte..end_byte] != replacement;
        resolved.push((
            BufferEdit {
                start,
                end,
                text: replacement,
            },
            changed,
        ));
    }
    resolved.sort_by_key(|(edit, _)| edit.start);
    let mut end = 0;
    for (edit, _) in &resolved {
        if edit.start < end {
            return Err("The language server returned overlapping edits");
        }
        end = edit.end;
    }
    Ok(resolved
        .into_iter()
        .rev()
        .filter_map(|(edit, changed)| changed.then_some(edit))
        .collect())
}

/// Map a point through formatting. Within a whitespace-only rewrite, keep
/// its distance to the next non-whitespace character in the same text.
pub fn formatted_offset(before: &str, edits: &[BufferEdit], offset: i32) -> i32 {
    let mut delta = 0;
    for edit in edits.iter().rev() {
        if offset < edit.start {
            break;
        }
        let inserted = edit.text.chars().count() as i32;
        if offset < edit.end {
            let old: Vec<_> = before
                .chars()
                .skip(edit.start as usize)
                .take((edit.end - edit.start) as usize)
                .collect();
            let new: Vec<_> = edit.text.chars().collect();
            let index = (offset - edit.start) as usize;
            let significant = |ch: &char| !ch.is_whitespace();
            let old_text = old.iter().filter(|ch| significant(ch));
            let new_text = new.iter().filter(|ch| significant(ch));
            let mapped = if old_text.eq(new_text) {
                let previous = old[..index].iter().filter(|ch| significant(ch)).count();
                let next = new
                    .iter()
                    .enumerate()
                    .filter(|(_, ch)| significant(ch))
                    .nth(previous)
                    .map_or(new.len(), |(i, _)| i);
                let spacing = old[index..]
                    .iter()
                    .take_while(|ch| ch.is_whitespace())
                    .count();
                let available = new[..next]
                    .iter()
                    .rev()
                    .take_while(|ch| ch.is_whitespace())
                    .count();
                next - spacing.min(available)
            } else {
                let suffix = old
                    .iter()
                    .rev()
                    .zip(new.iter().rev())
                    .take_while(|(a, b)| a == b)
                    .count();
                if index >= old.len() - suffix {
                    new.len() - (old.len() - index)
                } else {
                    index.min(new.len())
                }
            };
            return edit.start + delta + mapped as i32;
        }
        delta += inserted - (edit.end - edit.start);
    }
    offset + delta
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn document_changes_take_priority_and_resource_operations_refuse_the_batch() {
        let mut value = json!({"changes": {"file:///tmp/ignored": []}, "documentChanges": [
            {"textDocument": {"uri":"file:///tmp/a%20b", "version":2}, "edits":[]}
        ]});
        let files = parse_workspace_edit(&value).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[&PathBuf::from("/tmp/a b")].version, Some(2));
        assert!(check_version(Some(2), Some((Some(1), false))).is_err());
        assert!(check_version(Some(2), Some((Some(2), true))).is_err());
        assert!(check_version(Some(2), Some((Some(2), false))).is_ok());
        value["documentChanges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"delete", "uri":"file:///tmp/x"}));
        assert!(parse_workspace_edit(&value).is_err());
    }

    #[test]
    fn unversioned_changes_enforce_the_file_limit() {
        let mut changes = serde_json::Map::new();
        for index in 0..100 {
            changes.insert(format!("file:///tmp/{index}"), json!([]));
        }
        assert_eq!(
            parse_workspace_edit(&json!({"changes": changes}))
                .unwrap()
                .len(),
            100
        );
        changes.insert("file:///tmp/extra".into(), json!([]));
        assert!(parse_workspace_edit(&json!({"changes": changes})).is_err());
        assert!(local_path("file://remote/tmp/a").is_none());
        assert!(local_path("file:///tmp/%00").is_none());
    }

    #[test]
    fn location_links_select_the_symbol() {
        let target = json!([{"targetUri":"file:///tmp/a", "targetRange":{
            "start":{"line":0,"character":0},"end":{"line":2,"character":0}},
            "targetSelectionRange":{"start":{"line":0,"character":3},"end":{"line":0,"character":6}}
        }]);
        assert_eq!(locations(Some(&target))[0].range.start.character, 3);
    }

    #[test]
    fn validates_utf16_and_orders_edits_before_the_caller_mutates() {
        let edit = |start, end, text: &str| {
            TextEdit::new(
                Range::new(Position::new(0, start), Position::new(0, end)),
                text.to_string(),
            )
        };
        let edits = buffer_edits(
            "😀abc",
            &[edit(2, 2, "x"), edit(2, 2, "y"), edit(3, 5, "z")],
        )
        .unwrap();
        assert_eq!(
            edits
                .iter()
                .map(|edit| (edit.start, edit.end, edit.text.as_str()))
                .collect::<Vec<_>>(),
            [(2, 4, "z"), (1, 1, "y"), (1, 1, "x")]
        );
        assert!(buffer_edits("😀abc", &[edit(1, 2, "bad")]).is_err());
        assert!(buffer_edits("😀abc", &[edit(2, 4, "a"), edit(3, 5, "b")]).is_err());
        let edits = buffer_edits("fn  add", &[edit(0, 7, "  fn add")]).unwrap();
        assert_eq!(formatted_offset("fn  add", &edits, 4), 5);
    }
}
