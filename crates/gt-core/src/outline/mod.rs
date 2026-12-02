// SPDX-License-Identifier: GPL-3.0-or-later
//! Document symbols from LSP or the editor's lightweight source readers.

mod markdown;
mod nix;

use std::collections::HashMap;
use std::path::Path;

use lsp_types::{DocumentSymbol, DocumentSymbolResponse, Position, Range, SymbolKind};
use serde_json::Value;

pub use nix::defines_nixos_configurations;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// The text of this row. A Nix fallback row holds only its own path part;
    /// a server's row keeps the name the server gave it.
    pub name: String,
    /// The full dotted path from the visible root. This is the tooltip, the
    /// text the filter matches, and the name in log lines.
    pub path: String,
    pub detail: Option<String>,
    pub kind: SymbolKind,
    pub range: Range,
    pub selection_range: Range,
    pub children: Vec<Self>,
    // Merged Nix paths can have several disjoint source ranges.
    other_ranges: Vec<Range>,
}

impl Symbol {
    fn new(
        name: String,
        path: String,
        kind: SymbolKind,
        range: Range,
        selection_range: Range,
    ) -> Self {
        Self {
            name,
            path,
            detail: None,
            kind,
            range,
            selection_range,
            children: Vec::new(),
            other_ranges: Vec::new(),
        }
    }

    fn contains(&self, point: Position) -> bool {
        std::iter::once(&self.range)
            .chain(&self.other_ranges)
            .any(|range| {
                range.start <= point
                    && (point < range.end || (range.start == range.end && point == range.start))
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    Markdown,
    Nix { flake: bool },
}

impl Fallback {
    pub fn for_language(language: &str, path: Option<&Path>) -> Option<Self> {
        match language {
            "markdown" => Some(Self::Markdown),
            "nix" => Some(Self::Nix {
                flake: path
                    .and_then(Path::file_name)
                    .is_some_and(|name| name == "flake.nix"),
            }),
            _ => None,
        }
    }

    /// Whether this outline is shown even when the document's server has
    /// `documentSymbol`. nixd's outline is the full syntax tree, down to
    /// strings, list items and the words of `lib.mkIf`, without merging dotted
    /// and nested forms, so Nix files keep the editor's own (Kyle, Dec 1).
    pub fn preferred_over_server(self) -> bool {
        matches!(self, Self::Nix { .. })
    }

    pub fn source(self) -> &'static str {
        match self {
            Self::Markdown => "the Markdown outline",
            Self::Nix { .. } => "the Nix outline",
        }
    }

    pub fn read(self, text: &str) -> Vec<Symbol> {
        match self {
            Self::Markdown => markdown::read(text),
            Self::Nix { flake } => nix::read(text, flake),
        }
    }
}

/// Case-insensitive full-path filter, keeping the ancestors of matching
/// symbols. A symbol matches when its path (its ancestors' names joined with
/// `.` and then its own) contains the query.
pub fn filter(symbols: &[Symbol], query: &str) -> Vec<Symbol> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return symbols.to_vec();
    }
    fn matching(symbols: &[Symbol], query: &str) -> Vec<Symbol> {
        symbols
            .iter()
            .filter_map(|symbol| {
                let children = matching(&symbol.children, query);
                if children.is_empty() && !symbol.path.to_lowercase().contains(query) {
                    return None;
                }
                Some(Symbol {
                    name: symbol.name.clone(),
                    path: symbol.path.clone(),
                    detail: symbol.detail.clone(),
                    kind: symbol.kind,
                    range: symbol.range,
                    selection_range: symbol.selection_range,
                    children,
                    other_ranges: symbol.other_ranges.clone(),
                })
            })
            .collect()
    }
    matching(symbols, &query)
}

/// Index path to the deepest containing symbol. A flat server is allowed to
/// give a child a location outside its named parent's location.
pub fn innermost(symbols: &[Symbol], point: Position) -> Option<Vec<usize>> {
    let mut best = Vec::new();
    fn visit(symbols: &[Symbol], point: Position, path: &mut Vec<usize>, best: &mut Vec<usize>) {
        for (index, symbol) in symbols.iter().enumerate() {
            path.push(index);
            if path.len() > best.len() && symbol.contains(point) {
                best.clone_from(path);
            }
            visit(&symbol.children, point, path, best);
            path.pop();
        }
    }
    visit(symbols, point, &mut Vec::new(), &mut best);
    (!best.is_empty()).then_some(best)
}

pub fn count(symbols: &[Symbol]) -> usize {
    symbols.len()
        + symbols
            .iter()
            .map(|symbol| count(&symbol.children))
            .sum::<usize>()
}

pub fn from_lsp(value: Value, document_uri: &str) -> serde_json::Result<Vec<Symbol>> {
    fn nested(item: DocumentSymbol) -> Symbol {
        let name = item.name;
        let mut symbol = Symbol::new(
            name.clone(),
            name,
            item.kind,
            item.range,
            item.selection_range,
        );
        symbol.detail = item.detail;
        symbol.children = item
            .children
            .unwrap_or_default()
            .into_iter()
            .map(nested)
            .collect();
        symbol
    }
    /// Server names are never rewritten; only the dotted path joins them.
    fn assign_paths(symbols: &mut [Symbol], prefix: Option<&str>) {
        for symbol in symbols {
            let path = prefix.map_or_else(
                || symbol.name.clone(),
                |prefix| format!("{prefix}.{}", symbol.name),
            );
            symbol.path.clone_from(&path);
            assign_paths(&mut symbol.children, Some(&path));
        }
    }
    let mut symbols = match serde_json::from_value(value)? {
        None => Vec::new(),
        Some(DocumentSymbolResponse::Nested(items)) => items.into_iter().map(nested).collect(),
        Some(DocumentSymbolResponse::Flat(items)) => {
            let items: Vec<_> = items
                .into_iter()
                .filter(|item| item.location.uri.as_str() == document_uri)
                .collect();
            let mut names: HashMap<&str, Vec<usize>> = HashMap::new();
            for (index, item) in items.iter().enumerate() {
                names.entry(&item.name).or_default().push(index);
            }
            let mut children = vec![Vec::new(); items.len()];
            let mut parents = vec![None; items.len()];
            for (index, item) in items.iter().enumerate() {
                let Some(candidates) = item
                    .container_name
                    .as_deref()
                    .and_then(|name| names.get(name))
                else {
                    continue;
                };
                let range = item.location.range;
                let end = candidates.partition_point(|&candidate| candidate < index);
                let parent = candidates
                    .iter()
                    .copied()
                    .filter(|&candidate| candidate != index)
                    .filter(|&candidate| {
                        let other = items[candidate].location.range;
                        other.start <= range.start && other.end >= range.end && other != range
                    })
                    .min_by_key(|&candidate| {
                        let other = items[candidate].location.range;
                        (std::cmp::Reverse(other.start), other.end)
                    })
                    .or_else(|| end.checked_sub(1).map(|prior| candidates[prior]))
                    .or_else(|| {
                        (candidates.len() == 1 && candidates[0] != index).then_some(candidates[0])
                    });
                if let Some(parent) = parent {
                    children[parent].push(index);
                    parents[index] = Some(parent);
                }
            }
            let mut symbols: Vec<_> = items
                .into_iter()
                .map(|item| {
                    let range = item.location.range;
                    let name = item.name;
                    Some(Symbol::new(name.clone(), name, item.kind, range, range))
                })
                .collect();
            // Preserve input order. Any remaining nodes belong to a cycle or a
            // chain deeper than 64, and get a root of their own.
            fn take(
                index: usize,
                children: &[Vec<usize>],
                symbols: &mut [Option<Symbol>],
                depth: usize,
            ) -> Option<Symbol> {
                let mut symbol = symbols[index].take()?;
                if depth < 63 {
                    symbol.children = children[index]
                        .iter()
                        .filter_map(|&child| take(child, children, symbols, depth + 1))
                        .collect();
                }
                Some(symbol)
            }
            let mut result = Vec::new();
            for (index, _) in parents
                .iter()
                .enumerate()
                .filter(|(_, parent)| parent.is_none())
            {
                result.extend(take(index, &children, &mut symbols, 0));
            }
            for index in 0..symbols.len() {
                result.extend(take(index, &children, &mut symbols, 0));
            }
            result
        }
    };
    assign_paths(&mut symbols, None);
    Ok(symbols)
}

struct Lines<'a> {
    text: &'a str,
    starts: Vec<usize>,
    utf8_extra: Vec<(usize, usize)>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        let mut utf8_extra = Vec::new();
        if !text.is_ascii() {
            let mut total = 0;
            for (start, ch) in text.char_indices().filter(|(_, ch)| !ch.is_ascii()) {
                total += ch.len_utf8() - ch.len_utf16();
                utf8_extra.push((start + ch.len_utf8(), total));
            }
        }
        Self {
            text,
            starts,
            utf8_extra,
        }
    }

    fn position(&self, byte: usize) -> Position {
        let line = self.starts.partition_point(|&start| start <= byte) - 1;
        let start = self.starts[line];
        let extra_before = |byte| {
            let count = self.utf8_extra.partition_point(|&(end, _)| end <= byte);
            count
                .checked_sub(1)
                .map_or(0, |index| self.utf8_extra[index].1)
        };
        let column = (byte - start) - (extra_before(byte) - extra_before(start));
        Position::new(line as u32, column as u32)
    }

    fn range(&self, start: usize, end: usize) -> Range {
        Range::new(self.position(start), self.position(end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nix_keeps_the_editor_outline_and_markdown_takes_the_servers() {
        let module = Fallback::for_language("nix", Some(Path::new("/etc/nixos/configuration.nix")));
        let flake = Fallback::for_language("nix", Some(Path::new("/etc/nixos/flake.nix")));
        let notes = Fallback::for_language("markdown", Some(Path::new("notes.md")));
        assert!(module.is_some_and(Fallback::preferred_over_server));
        assert!(flake.is_some_and(Fallback::preferred_over_server));
        assert!(!notes.is_some_and(Fallback::preferred_over_server));
    }

    #[test]
    fn server_shapes_and_filter_preserve_the_jump() {
        let uri = "file:///example";
        let whole = Lines::new("mod sample\nfn work\n").range(0, 19);
        let name = Range::new(Position::new(1, 3), Position::new(1, 7));
        let nested = from_lsp(json!([{
            "name": "sample", "kind": 2, "range": whole, "selectionRange": whole,
            "children": [{"name":"work","kind":12,"detail":"()","range":name,"selectionRange":name}]
        }]), uri).unwrap();
        let filtered = filter(&nested, " Work ");
        assert_eq!(filtered, nested);
        assert_eq!(filtered[0].children[0].selection_range, name);
        assert_eq!(filtered[0].children[0].detail.as_deref(), Some("()"));
        assert_eq!(innermost(&filtered, Position::new(1, 5)), Some(vec![0, 0]));
        assert_eq!(innermost(&filtered, name.end), Some(vec![0]));
        let flat = from_lsp(json!([
            {"name":"work","kind":12,"containerName":"sample","location":{"uri":uri,"range":name}},
            {"name":"sample","kind":2,"location":{"uri":uri,"range":whole}},
            {"name":"other file","kind":12,"location":{"uri":"file:///other","range":name}}
        ]), uri).unwrap();
        assert_eq!(flat[0].children[0].selection_range, name);
        assert_eq!(count(&flat), 2);
        assert!(from_lsp(Value::Null, uri).unwrap().is_empty());
        assert!(filter(&nested, "missing").is_empty());
    }

    #[test]
    fn server_names_are_kept_and_paths_join_their_ancestors() {
        let uri = "file:///example";
        let whole = Lines::new("mod sample\nfn work\n").range(0, 19);
        let name = Range::new(Position::new(1, 3), Position::new(1, 7));
        let nested = from_lsp(
            json!([{
                "name": "Point", "kind": 23, "range": whole, "selectionRange": whole,
                "children": [{
                    "name": "x.y", "kind": 8, "range": name, "selectionRange": name,
                    "children": [{
                        "name": "plain", "kind": 8, "range": name, "selectionRange": name
                    }]
                }]
            }]),
            uri,
        )
        .unwrap();
        assert_eq!(nested[0].name, "Point");
        assert_eq!(nested[0].children[0].name, "x.y");
        assert_eq!(nested[0].children[0].path, "Point.x.y");
        assert_eq!(nested[0].children[0].children[0].path, "Point.x.y.plain");
        let flat = from_lsp(
            json!([
                {"name":"x.y","kind":8,"containerName":"Point","location":{"uri":uri,"range":name}},
                {"name":"Point","kind":23,"location":{"uri":uri,"range":whole}}
            ]),
            uri,
        )
        .unwrap();
        assert_eq!(flat[0].children[0].name, "x.y");
        assert_eq!(flat[0].children[0].path, "Point.x.y");

        let filtered = filter(&nested, "point.x.y");
        assert_eq!(filtered[0].name, "Point");
        assert_eq!(filtered[0].children[0].children[0].path, "Point.x.y.plain");
        assert_eq!(
            filter(&nested, "x.y.plain")[0].children[0].children.len(),
            1
        );
        assert!(filter(&nested, "absent").is_empty());
    }
}
