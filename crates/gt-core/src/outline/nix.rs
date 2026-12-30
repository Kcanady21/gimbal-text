// SPDX-License-Identifier: GPL-3.0-or-later
//! A tolerant source reader for module attrsets. It never evaluates Nix.

use std::collections::HashMap;

use lsp_types::{Range, SymbolKind};

use super::{Lines, Symbol};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind<'a> {
    Word(&'a str),
    Quoted(&'a str),
    Dynamic,
    Open(u8),
    Close(u8),
    Dot,
    Equal,
    Semi,
    Colon,
    At,
    Other,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: Kind<'a>,
    start: usize,
    end: usize,
    mate: Option<usize>,
}

#[derive(Clone, Copy)]
enum Literal {
    Quoted,
    Indented,
    Interpolation(usize),
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'\'')
}

/// A Nix identifier: an ASCII letter or underscore, then the characters the
/// lexer treats as name bytes. Anything else needs the quotes kept.
fn plain_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(name_byte)
}

/// The row text for one path part. Quoted names keep their quotes when the
/// text is not a plain identifier, so `"foo.conf"` never looks like a path.
fn display_name(name: &str) -> String {
    if plain_identifier(name) {
        name.to_owned()
    } else {
        format!("\"{name}\"")
    }
}

fn comment_end(source: &[u8], mut at: usize) -> Option<usize> {
    let rest = &source[at..];
    if rest.starts_with(b"#") {
        return Some(
            at + rest
                .iter()
                .position(|&byte| byte == b'\n')
                .unwrap_or(rest.len()),
        );
    }
    if rest.starts_with(b"/*") {
        at += 2;
        return Some(
            at + source[at..]
                .windows(2)
                .position(|pair| pair == b"*/")
                .map_or(source.len() - at, |offset| offset + 2),
        );
    }
    None
}

/// Skip a complete literal, including strings nested inside interpolation.
/// The stack is explicit so unfinished or deeply nested text remains safe.
fn literal_end(source: &[u8], mut at: usize, first: Literal) -> (usize, bool) {
    let mut stack = vec![first];
    let mut plain = true;
    while at < source.len() {
        let rest = &source[at..];
        match stack.last_mut().expect("open literal") {
            Literal::Quoted | Literal::Indented if rest.starts_with(b"${") => {
                plain = false;
                stack.push(Literal::Interpolation(1));
                at += 2;
            }
            Literal::Quoted => match rest[0] {
                b'\\' => {
                    plain = false;
                    at = (at + 2).min(source.len());
                }
                b'"' => {
                    stack.pop();
                    at += 1;
                }
                _ => at += 1,
            },
            Literal::Indented if rest.starts_with(b"'''") || rest.starts_with(b"''$") => at += 3,
            Literal::Indented if rest.starts_with(b"''\\") => at = (at + 4).min(source.len()),
            Literal::Indented if rest.starts_with(b"''") => {
                stack.pop();
                at += 2;
            }
            Literal::Indented => at += 1,
            Literal::Interpolation(depth) => {
                if let Some(end) = comment_end(source, at) {
                    at = end;
                } else if rest.starts_with(b"''") {
                    stack.push(Literal::Indented);
                    at += 2;
                } else {
                    match rest[0] {
                        b'"' => stack.push(Literal::Quoted),
                        b'{' => *depth += 1,
                        b'}' => {
                            *depth -= 1;
                            if *depth == 0 {
                                stack.pop();
                            }
                        }
                        _ => {}
                    }
                    at += 1;
                }
            }
        }
        if stack.is_empty() {
            return (at, plain);
        }
    }
    (at, false)
}

fn lex(text: &str) -> Vec<Token<'_>> {
    let source = text.as_bytes();
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut opens = Vec::new();
    let mut at = 0;
    while at < source.len() {
        let start = at;
        let rest = &source[at..];
        let byte = rest[0];
        at += 1;
        let kind = match byte {
            b if b.is_ascii_whitespace() => continue,
            b'#' | b'/' if let Some(end) = comment_end(source, start) => {
                at = end;
                continue;
            }
            b'"' => {
                let (end, plain) = literal_end(source, at, Literal::Quoted);
                at = end;
                if plain {
                    Kind::Quoted(&text[start + 1..end - 1])
                } else {
                    Kind::Other
                }
            }
            b'\'' if rest.starts_with(b"''") => {
                at = literal_end(source, start + 2, Literal::Indented).0;
                Kind::Other
            }
            b'$' if rest.starts_with(b"${") => {
                at = literal_end(source, start + 2, Literal::Interpolation(1)).0;
                Kind::Dynamic
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                while source.get(at).is_some_and(|&b| name_byte(b)) {
                    at += 1;
                }
                if source[at..].starts_with(b"://") {
                    while source.get(at).is_some_and(|&b| {
                        !b.is_ascii_whitespace() && !matches!(b, b';' | b')' | b']' | b'}')
                    }) {
                        at += 1;
                    }
                    Kind::Other
                } else {
                    Kind::Word(&text[start..at])
                }
            }
            b'{' | b'[' | b'(' => Kind::Open(byte),
            b'}' => Kind::Close(b'{'),
            b']' => Kind::Close(b'['),
            b')' => Kind::Close(b'('),
            b'.' => Kind::Dot,
            b'=' if !rest.starts_with(b"==") => Kind::Equal,
            b'=' => {
                at += 1;
                Kind::Other
            }
            b';' => Kind::Semi,
            b':' => Kind::Colon,
            b'@' => Kind::At,
            _ => {
                // Advance over a whole character so token offsets stay UTF-8.
                at = start + text[start..].chars().next().expect("character").len_utf8();
                Kind::Other
            }
        };
        let index = tokens.len();
        let mate = match kind {
            Kind::Open(_) => {
                opens.push(index);
                None
            }
            Kind::Close(open)
                if opens
                    .last()
                    .is_some_and(|&i| tokens[i].kind == Kind::Open(open)) =>
            {
                let other = opens.pop().expect("open delimiter");
                tokens[other].mate = Some(index);
                Some(other)
            }
            _ => None,
        };
        tokens.push(Token {
            kind,
            start,
            end: at,
            mate,
        });
    }
    tokens
}

#[derive(Clone, Copy)]
struct Part<'a> {
    name: Option<&'a str>,
    start: usize,
    end: usize,
}

struct Entry<'a> {
    path: Vec<Part<'a>>,
    end: usize,
    children: Vec<Self>,
}

struct Reader<'a> {
    lines: Lines<'a>,
    tokens: Vec<Token<'a>>,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            lines: Lines::new(text),
            tokens: lex(text),
        }
    }

    fn kind(&self, index: usize) -> Kind<'a> {
        self.tokens
            .get(index)
            .map_or(Kind::Other, |token| token.kind)
    }

    fn indent(&self, index: usize) -> Option<usize> {
        let start = self.tokens[index].start;
        let line = self.lines.starts.partition_point(|&at| at <= start) - 1;
        let prefix = &self.lines.text[self.lines.starts[line]..start];
        prefix
            .bytes()
            .all(|byte| matches!(byte, b' ' | b'\t'))
            .then_some(prefix.len())
    }

    fn assignment(&self, mut at: usize, end: usize) -> Result<(Vec<Part<'a>>, usize), usize> {
        let mut path = Vec::new();
        while at < end {
            let token = self.tokens[at];
            let (name, start, finish) = match token.kind {
                Kind::Word(name) => (Some(name), token.start, token.end),
                Kind::Quoted(name) => (Some(name), token.start + 1, token.end - 1),
                Kind::Dynamic => (None, token.start, token.end),
                _ => return Err(at),
            };
            path.push(Part {
                name,
                start,
                end: finish,
            });
            at += 1;
            match self.kind(at) {
                Kind::Equal if at < end => return Ok((path, at + 1)),
                Kind::Dot => at += 1,
                _ => return Err(at),
            }
        }
        Err(at)
    }

    fn dedented_assignment(&self, at: usize, end: usize, indent: Option<usize>) -> bool {
        matches!(self.kind(at), Kind::Word(_) | Kind::Quoted(_))
            && indent.is_some_and(|indent| self.indent(at).is_some_and(|here| here <= indent))
            && self.assignment(at, end).is_ok()
    }

    /// Skip an RHS to its separator. A let has its own semicolons; with and
    /// assert each consume one. Matched delimiters skip in constant time.
    fn value_end(&self, mut at: usize, end: usize, indent: Option<usize>) -> usize {
        let start = at;
        let mut lets: usize = 0;
        let mut prefixes = 0;
        while at < end {
            let token = self.tokens[at];
            match token.kind {
                Kind::Open(_) if token.mate.is_some_and(|mate| mate < end) => {
                    at = token.mate.expect("paired delimiter") + 1;
                    continue;
                }
                Kind::Word("let") => lets += 1,
                Kind::Word("in") if lets > 0 => lets -= 1,
                Kind::Word("with" | "assert") if lets == 0 => prefixes += 1,
                Kind::Semi if lets == 0 && prefixes == 0 => return at,
                Kind::Semi if lets == 0 => prefixes -= 1,
                Kind::Close(_) | Kind::Word("in") if lets == 0 => return at,
                _ if at > start
                    && lets == 0
                    && prefixes == 0
                    && self.dedented_assignment(at, end, indent) =>
                {
                    return at;
                }
                _ => {}
            }
            at += 1;
        }
        at
    }

    fn entries(
        &self,
        mut at: usize,
        end: usize,
        parent_indent: Option<usize>,
        bindings: bool,
        depth: usize,
        recover: bool,
    ) -> (Vec<Entry<'a>>, usize) {
        let mut entries = Vec::new();
        while at < end {
            match self.kind(at) {
                Kind::Close(_) => break,
                Kind::Word("in") if bindings => break,
                Kind::Word("inherit") => {
                    at = self.value_end(at + 1, end, self.indent(at));
                    if self.kind(at) == Kind::Semi {
                        at += 1;
                    }
                    continue;
                }
                _ => {}
            }
            let (path, value) = match self.assignment(at, end) {
                Ok(assignment) => assignment,
                Err(next) => {
                    at = self.tokens[at]
                        .mate
                        .filter(|&mate| mate > at && mate < end)
                        .map_or(next.max(at + 1), |mate| mate + 1);
                    continue;
                }
            };
            let indent = self.indent(at);
            if parent_indent
                .zip(indent)
                .is_some_and(|(parent, child)| child <= parent)
            {
                break;
            }
            let mut children = Vec::new();
            let mut next = value;
            // A wrapper's arguments end with this assignment, not with the
            // enclosing set. Without this, `x = lib.mkIf c true;` would take
            // the next assignment's set as its argument.
            let value_limit = self.value_end(value, end, indent).min(end);
            let literal = self.literal_sets(value, value_limit).or_else(|| {
                self.is_set(value, value_limit).then(|| {
                    let after = self.tokens[value]
                        .mate
                        .filter(|&close| close < value_limit)
                        .map_or(value_limit, |close| close + 1);
                    (vec![value], after)
                })
            });
            if depth < 48
                && let Some((sets, after_wrapper)) = literal
            {
                let mut resume = after_wrapper;
                for open in sets {
                    let close = self.tokens[open].mate.filter(|&close| close < end);
                    let expected = close.map_or(end, |close| close + 1);
                    let (set_children, after) =
                        self.set_entries(open, end, indent.filter(|_| recover), depth + 1);
                    children.extend(set_children);
                    // A dedented assignment recovered before the set's own
                    // close must stay visible to the enclosing scope.
                    if after != expected && after < resume {
                        resume = after;
                    }
                }
                next = resume;
            }
            let finish = if self.dedented_assignment(next, end, indent) {
                next
            } else {
                self.value_end(next, end, indent)
            };
            next = finish + usize::from(matches!(self.kind(finish), Kind::Semi) && finish < end);

            if depth == 0
                && !bindings
                && path.len() == 1
                && path[0].name == Some("outputs")
                && children.is_empty()
                && let Some(set) = self.returned(value, finish).0
            {
                children = self.set_entries(set, finish, None, 1).0;
            }
            entries.push(Entry {
                path,
                end: self.tokens[next - 1].end,
                children,
            });
            at = next;
        }
        (entries, at)
    }

    /// The first delimiter of `open` at this expression's own level. Groups
    /// in the condition, such as parentheses or a list, are skipped whole.
    fn top_level_open(&self, mut at: usize, end: usize, open: u8) -> Option<usize> {
        while at < end {
            match self.kind(at) {
                Kind::Open(byte) if byte == open => return Some(at),
                Kind::Open(_) => {
                    let mate = self.tokens[at].mate?;
                    if mate >= end {
                        return None;
                    }
                    at = mate + 1;
                }
                _ => at += 1,
            }
        }
        None
    }

    /// The literal sets a value supplies and the token after the wrapper.
    fn literal_sets(&self, value: usize, end: usize) -> Option<(Vec<usize>, usize)> {
        let mut at = value;
        if self.kind(at) == Kind::Word("lib") && self.kind(at + 1) == Kind::Dot {
            at += 2;
        }
        let name = match self.kind(at) {
            Kind::Word(name @ ("mkIf" | "mkMerge" | "mkDefault" | "mkForce" | "mkOverride")) => {
                name
            }
            _ => return None,
        };
        at += 1;
        if name == "mkMerge" {
            let list = self.top_level_open(at, end, b'[')?;
            let close = self.tokens[list].mate.filter(|&close| close < end);
            let limit = close.unwrap_or(end);
            let after = close.map_or(end, |close| close + 1);
            let mut sets = Vec::new();
            let mut at = list + 1;
            while at < limit {
                if self.kind(at) == Kind::Open(b'{') && self.is_set(at, limit) {
                    sets.push(at);
                    at = self.tokens[at].mate.map_or(at + 1, |mate| mate + 1);
                } else if self.kind(at) == Kind::Open(b'(') {
                    // A merged element may be a wrapped set, such as
                    // `(lib.mkIf c { ... })`.
                    if let Some(close) = self.tokens[at].mate.filter(|&mate| mate < limit) {
                        if let Some((wrapped, _)) = self.literal_sets(at + 1, close) {
                            sets.extend(wrapped);
                        }
                        at = close + 1;
                    } else {
                        at += 1;
                    }
                } else if matches!(self.kind(at), Kind::Open(_)) {
                    at = self.tokens[at]
                        .mate
                        .map_or(at + 1, |mate| (mate + 1).min(limit));
                } else {
                    at += 1;
                }
            }
            Some((sets, after))
        } else {
            // mkIf's condition runs up to the set, and mkDefault, mkForce and
            // mkOverride's arguments do too. A parenthesised or bracketed
            // condition is skipped, so only its last literal set is read.
            let open = self.top_level_open(at, end, b'{')?;
            if !self.is_set(open, end) {
                return None;
            }
            let after = self.tokens[open]
                .mate
                .filter(|&close| close < end)
                .map_or(end, |close| close + 1);
            Some((vec![open], after))
        }
    }

    fn is_set(&self, at: usize, end: usize) -> bool {
        at < end
            && self.kind(at) == Kind::Open(b'{')
            && !self.tokens[at].mate.is_some_and(|close| {
                close < end && matches!(self.kind(close + 1), Kind::At | Kind::Colon)
            })
    }

    fn set_entries(
        &self,
        open: usize,
        limit: usize,
        indent: Option<usize>,
        depth: usize,
    ) -> (Vec<Entry<'a>>, usize) {
        let close = self.tokens[open].mate.filter(|&close| close < limit);
        let end = close.unwrap_or(limit);
        let (entries, at) = self.entries(
            open + 1,
            end,
            indent,
            false,
            depth,
            close.is_none() || indent.is_some(),
        );
        (entries, at + usize::from(close == Some(at)))
    }

    /// Peel function arguments, parentheses, rec, with and top-level let.
    /// Anything that needs evaluation is outside the reader's scope.
    fn returned(&self, mut at: usize, mut end: usize) -> (Option<usize>, Vec<Entry<'a>>) {
        let mut bindings = Vec::new();
        while at < end {
            match self.kind(at) {
                Kind::Open(b'{') if self.is_set(at, end) => return (Some(at), bindings),
                Kind::Open(b'{') => {
                    let Some(close) = self.tokens[at].mate else {
                        break;
                    };
                    at = close + 1;
                    if self.kind(at) == Kind::At {
                        at += 2;
                    }
                    if self.kind(at) != Kind::Colon {
                        break;
                    }
                    at += 1;
                }
                Kind::Word(_) if self.kind(at + 1) == Kind::At => at += 2,
                Kind::Word(_) if self.kind(at + 1) == Kind::Colon => at += 2,
                Kind::Word("rec") => at += 1,
                Kind::Word("with" | "assert") => {
                    at = self.value_end(at + 1, end, self.indent(at)) + 1
                }
                Kind::Word("let") => {
                    let (entries, next) = self.entries(at + 1, end, None, true, 1, false);
                    bindings.extend(entries);
                    if self.kind(next) != Kind::Word("in") {
                        break;
                    }
                    at = next + 1;
                }
                Kind::Open(b'(') => {
                    end = self.tokens[at].mate.unwrap_or(end).min(end);
                    at += 1;
                }
                _ => break,
            }
        }
        (None, bindings)
    }
}

#[derive(Default)]
struct Nodes<'a> {
    names: HashMap<&'a str, usize>,
    items: Vec<Node<'a>>,
}

struct Node<'a> {
    symbol: Symbol,
    children: Nodes<'a>,
    folded: usize,
}

impl<'a> Nodes<'a> {
    fn add(
        &mut self,
        part: Part<'a>,
        range: Range,
        selection: Range,
        name: String,
        path: String,
        kind: SymbolKind,
    ) -> &mut Node<'a> {
        let key = part.name.expect("static attribute");
        let index = *self.names.entry(key).or_insert_with(|| {
            self.items.push(Node {
                symbol: Symbol::new(name, path, kind, range, selection),
                children: Nodes::default(),
                folded: 0,
            });
            self.items.len() - 1
        });
        let node = &mut self.items[index];
        if node.symbol.range != range && node.symbol.other_ranges.last() != Some(&range) {
            node.symbol.other_ranges.push(range);
        }
        node
    }

    fn finish(self) -> Vec<Symbol> {
        self.items
            .into_iter()
            .map(|mut node| {
                node.symbol.children = node.children.finish();
                if node.folded > 0 {
                    let suffix = if node.folded == 1 { "" } else { "s" };
                    node.symbol.detail = Some(format!("{} assignment{suffix}", node.folded));
                }
                node.symbol
            })
            .collect()
    }
}

fn leaf_count(entries: &[Entry<'_>]) -> usize {
    entries
        .iter()
        .map(|entry| leaf_count(&entry.children).max(1))
        .sum()
}

/// Add assignments within one display scope. A block resets the two-part
/// quota for its children. The entries behind a two-part path are counted.
fn add_entries<'a>(
    lines: &Lines<'a>,
    nodes: &mut Nodes<'a>,
    entries: &[Entry<'a>],
    prefix: Option<&str>,
    blocks: &[&str],
    depth: usize,
) {
    for entry in entries {
        add_path(lines, nodes, entry, &entry.path, prefix, blocks, depth);
    }
}

fn add_path<'a>(
    lines: &Lines<'a>,
    nodes: &mut Nodes<'a>,
    entry: &Entry<'a>,
    path: &[Part<'a>],
    prefix: Option<&str>,
    blocks: &[&str],
    depth: usize,
) {
    let Some((&part, rest)) = path.split_first() else {
        return;
    };
    let Some(key) = part.name else { return };
    let display = display_name(key);
    let name = prefix.map_or_else(|| display.clone(), |prefix| format!("{prefix}.{display}"));
    let from = part.start;
    let is_block = depth == 0 && blocks.contains(&key);
    let has_children = !rest.is_empty() || !entry.children.is_empty();
    let kind = if has_children || is_block {
        SymbolKind::OBJECT
    } else {
        SymbolKind::PROPERTY
    };
    let next_prefix = (!is_block).then(|| display.clone());
    let range = lines.range(from, entry.end);
    let selection = lines.range(part.start, part.end);
    let node = nodes.add(part, range, selection, display, name, kind);

    if depth == 1 {
        node.folded += if !rest.is_empty() {
            leaf_count(&entry.children).max(1)
        } else {
            leaf_count(&entry.children)
        };
        return;
    }
    if !rest.is_empty() {
        if rest[0].name.is_none() {
            node.folded += leaf_count(&entry.children).max(1);
        } else {
            add_path(
                lines,
                &mut node.children,
                entry,
                rest,
                next_prefix.as_deref(),
                &[],
                usize::from(!is_block),
            );
        }
    } else {
        add_entries(
            lines,
            &mut node.children,
            &entry.children,
            next_prefix.as_deref(),
            &[],
            usize::from(!is_block),
        );
    }
}

pub(super) fn read(text: &str, flake: bool) -> Vec<Symbol> {
    let reader = Reader::new(text);
    let (set, bindings) = reader.returned(0, reader.tokens.len());
    let mut nodes = Nodes::default();
    if let (Some(first), Some(last)) = (bindings.first(), bindings.last()) {
        let start = reader
            .tokens
            .iter()
            .rev()
            .find(|token| token.start < first.path[0].start && token.kind == Kind::Word("let"))
            .map_or(first.path[0].start, |token| token.start);
        let part = Part {
            name: Some("let"),
            start,
            end: start + 3,
        };
        let group = nodes.add(
            part,
            reader.lines.range(start, last.end),
            reader.lines.range(part.start, part.end),
            "let".to_owned(),
            "let".to_owned(),
            SymbolKind::NAMESPACE,
        );
        for entry in &bindings {
            let part = entry.path[0];
            if let Some(name) = part.name {
                let display = display_name(name);
                let path = format!("let.{display}");
                group.children.add(
                    part,
                    reader.lines.range(part.start, entry.end),
                    reader.lines.range(part.start, part.end),
                    display,
                    path,
                    SymbolKind::VARIABLE,
                );
            }
        }
    }
    if let Some(set) = set {
        let (entries, _) = reader.set_entries(set, reader.tokens.len(), None, 0);
        let blocks: &[_] = if flake {
            &["outputs"]
        } else {
            &["imports", "options", "config"]
        };
        add_entries(&reader.lines, &mut nodes, &entries, None, blocks, 0);
    }
    nodes.finish()
}

/// Detect a statically named NixOS configuration output in a project flake.
pub fn defines_nixos_configurations(text: &str) -> bool {
    let outline = read(text, true);
    outline.iter().any(|item| {
        item.name == "outputs"
            && item
                .children
                .iter()
                .any(|output| output.name == "nixosConfigurations")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Position;
    use std::fmt::Write;
    use std::time::{Duration, Instant};

    fn named<'a>(items: &'a [Symbol], path: &str) -> &'a Symbol {
        items
            .iter()
            .find(|item| item.path == path)
            .unwrap_or_else(|| panic!("missing {path}: {items:?}"))
    }

    #[test]
    fn module_merges_deep_dotted_and_nested_assignments_with_disjoint_ranges() {
        let source = r#"{ config, pkgs, ... }:
let
  user = "kyle";
  port = 22;
in {
  imports = [ ./hardware-configuration.nix ];
  services.openssh.enable = true;
  programs.firefox.enable = true;
  services = {
    openssh = {
      settings.PasswordAuthentication = false;
      ports = [ port ];
    };
  };
  networking.hostName = "gimbal-desktop";
  boot.loader.systemd-boot.enable = true;
  environment.systemPackages = with pkgs; [ vim ];
  users.users.${user}.isNormalUser = true;
  options.demo.enable = true;
  config = { services.displayManager.enable = true; };
}"#;
        let symbols = read(source, false);
        let ssh = named(&named(&symbols, "services").children, "services.openssh");
        assert_eq!(ssh.detail.as_deref(), Some("3 assignments"));
        assert_eq!(ssh.selection_range.start, Position::new(6, 11));
        assert_eq!(
            super::super::innermost(&symbols, Position::new(11, 9)),
            Some(vec![2, 0])
        );
        assert_eq!(
            super::super::innermost(&symbols, Position::new(7, 15)),
            Some(vec![3, 0])
        );
        for (group, second) in [
            ("programs", "programs.firefox"),
            ("networking", "networking.hostName"),
            ("boot", "boot.loader"),
            ("environment", "environment.systemPackages"),
            ("users", "users.users"),
        ] {
            named(&named(&symbols, group).children, second);
        }
        let bindings = named(&symbols, "let");
        assert_eq!(bindings.children.len(), 2);
        named(&symbols, "imports");
        named(&symbols, "options");
        let config = named(&symbols, "config");
        named(
            &named(&config.children, "services").children,
            "services.displayManager",
        );
    }

    #[test]
    fn home_manager_supports_with_and_quoted_names() {
        let symbols = read(
            r#"{ pkgs, ... }: with pkgs; {
          home.packages = with pkgs; [ firefox ];
          home.stateVersion = "26.11";
          programs = {
          firefox.enable = true;
          };
          home-manager.users."ky lé".programs.firefox.enable = true;
          xdg."café 😀" = true;
        }"#,
            false,
        );
        named(&named(&symbols, "home").children, "home.stateVersion");
        named(&named(&symbols, "programs").children, "programs.firefox");
        let hm = named(
            &named(&symbols, "home-manager").children,
            "home-manager.users",
        );
        assert_eq!(hm.detail.as_deref(), Some("1 assignment"));
        let xdg = named(&named(&symbols, "xdg").children, "xdg.\"café 😀\"");
        assert_eq!(xdg.name, "\"café 😀\"");
        assert_eq!(
            xdg.selection_range.end.character - xdg.selection_range.start.character,
            7
        );
    }

    #[test]
    fn gimbal_flake_inputs_outputs_and_dynamic_package_names() {
        let source = include_str!("../../tests/fixtures/outline/flake.nix");
        assert!(defines_nixos_configurations(source));
        assert!(!defines_nixos_configurations(
            r#"{ description = "nixosConfigurations"; outputs = _: { packages.name = {}; }; }"#
        ));
        let symbols = read(source, true);
        let inputs = named(&symbols, "inputs");
        for input in [
            "inputs.nixpkgs",
            "inputs.home-manager",
            "inputs.gimbal-files",
        ] {
            named(&inputs.children, input);
        }
        let outputs = named(&symbols, "outputs");
        let systems = named(&outputs.children, "nixosConfigurations");
        named(&systems.children, "nixosConfigurations.gimbal-vm");
        named(&systems.children, "nixosConfigurations.gimbal-installer");
        named(&outputs.children, "packages");
        named(&outputs.children, "checks");
        let dev = read(
            "{ outputs = { self, ... }: { devShells.x86 = {}; }; }",
            true,
        );
        named(&named(&dev, "outputs").children, "devShells");
    }

    #[test]
    fn comments_and_strings_with_delimiters_do_not_create_assignments() {
        let source = r#"{
          # false.attr = { opens = true;
          /* other.bad = { ignored = true; */
          services.demo.text = "body { bad = ${"inner } ="}; \"more\"";
          services.demo.script = ''
            } also.false = true; ''${notInterpreted} ${if true then "}" else "="}
          '';
          networking.hostName = "ok";
        }"#;
        let symbols = read(source, false);
        assert_eq!(symbols.len(), 2);
        let demo = named(&named(&symbols, "services").children, "services.demo");
        assert_eq!(demo.detail.as_deref(), Some("2 assignments"));
        named(&symbols, "networking");
    }

    #[test]
    fn an_unbalanced_set_recovers_the_next_dedented_assignment() {
        let source = r#"{
  boot.loader = true;
  services = {
    openssh.enable = true;
  networking.hostName = "still here";
}"#;
        let symbols = read(source, false);
        named(&named(&symbols, "services").children, "services.openssh");
        named(
            &named(&symbols, "networking").children,
            "networking.hostName",
        );
        for source in [
            "{",
            "{ services =",
            "{ \"broken",
            "{ imports = [",
            "{ a = \"€\\€\"",
            "{ ${x.",
            "",
        ] {
            let _ = read(source, false);
        }
    }

    #[test]
    fn child_rows_show_only_their_part_and_keep_the_full_path() {
        let source = r#"{
  services.openssh.enable = true;
  services = { printing.enable = true; };
  inputs.nixpkgs.url = "x";
  inputs.nixpkgs-unstable.url = "y";
  nixosConfigurations.gimbal-vm = { };
  lib = { installerInterface = { }; };
  environment."foo.conf".text = "x";
  xdg."café 😀" = true;
}"#;
        let symbols = read(source, false);
        fn pairs(items: &[Symbol]) -> Vec<(&str, &str)> {
            items
                .iter()
                .map(|item| (item.name.as_str(), item.path.as_str()))
                .collect()
        }
        assert_eq!(
            pairs(&named(&symbols, "services").children),
            [
                ("openssh", "services.openssh"),
                ("printing", "services.printing"),
            ]
        );
        assert_eq!(
            pairs(&named(&symbols, "inputs").children),
            [
                ("nixpkgs", "inputs.nixpkgs"),
                ("nixpkgs-unstable", "inputs.nixpkgs-unstable"),
            ]
        );
        assert_eq!(
            pairs(&named(&symbols, "nixosConfigurations").children),
            [("gimbal-vm", "nixosConfigurations.gimbal-vm")]
        );
        assert_eq!(
            pairs(&named(&symbols, "lib").children),
            [("installerInterface", "lib.installerInterface")]
        );
        let environment = named(&symbols, "environment");
        assert_eq!(
            pairs(&environment.children),
            [("\"foo.conf\"", "environment.\"foo.conf\"")]
        );
        let xdg = named(&symbols, "xdg");
        assert_eq!(pairs(&xdg.children), [("\"café 😀\"", "xdg.\"café 😀\"")]);
        assert_eq!(
            format!("environment.etc.{}", display_name("foo.conf")),
            "environment.etc.\"foo.conf\""
        );

        let filtered = super::super::filter(&symbols, "services.openssh");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "services");
        assert_eq!(filtered[0].children[0].name, "openssh");
        assert_eq!(filtered[0].children[0].path, "services.openssh");
        for query in ["openssh", "ssh", "Services.OpenSSH"] {
            let filtered = super::super::filter(&symbols, query);
            assert_eq!(filtered[0].children[0].path, "services.openssh");
        }
        assert!(super::super::filter(&symbols, "zzz").is_empty());
    }

    #[test]
    fn module_wrappers_are_read_through_their_literal_sets() {
        let source = include_str!("../../tests/fixtures/outline/encryption.nix");
        let symbols = read(source, false);
        let config = named(&symbols, "config");
        assert_eq!(
            config
                .children
                .iter()
                .map(|item| item.path.as_str())
                .collect::<Vec<_>>(),
            ["assertions"]
        );

        let merged = read(
            r#"{ config = lib.mkMerge [
              { services.openssh.enable = true; }
              { services.nginx.enable = true; }
            ]; }"#,
            false,
        );
        let services = named(&named(&merged, "config").children, "services");
        assert_eq!(
            services
                .children
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["openssh", "nginx"]
        );
        let followed = read(
            r#"{ config = lib.mkMerge [
              { services.openssh.enable = true; }
            ]; networking.hostName = "after"; }"#,
            false,
        );
        named(
            &named(&followed, "networking").children,
            "networking.hostName",
        );

        for wrapper in [
            "lib.mkDefault { services.demo.enable = true; }",
            "mkForce { services.demo.enable = true; }",
            "lib.mkOverride 100 { services.demo.enable = true; }",
            "mkOverride 100 { services.demo.enable = true; }",
        ] {
            let source = format!("{{ config = {wrapper}; }}");
            let symbols = read(&source, false);
            let demo = named(
                &named(&named(&symbols, "config").children, "services").children,
                "services.demo",
            );
            assert_eq!(demo.path, "services.demo");
        }

        let unbalanced = read(
            "{ config = lib.mkIf (config.gimbal.encryption.enable) {\n\
             services.openssh.enable = true;\n",
            false,
        );
        let config = named(&unbalanced, "config");
        assert_eq!(config.children[0].path, "services");
        assert_eq!(config.children[0].children[0].path, "services.openssh");
    }

    #[test]
    fn a_wrapper_with_a_plain_value_stops_at_its_own_semicolon() {
        for value in [
            "lib.mkIf c true",
            "lib.mkDefault 16",
            "mkForce \"s\"",
            "lib.mkIf (a == b) y",
        ] {
            let source = format!("{{ x = {value}; services.openssh.enable = true; }}");
            let symbols = read(&source, false);
            assert!(named(&symbols, "x").children.is_empty(), "{value}");
            named(&named(&symbols, "services").children, "services.openssh");
            assert_eq!(symbols.len(), 2, "{value}");
        }
    }

    #[test]
    fn mk_merge_reads_parenthesised_wrapped_elements() {
        let symbols = read(
            r#"{ config = lib.mkMerge [
              { services.openssh.enable = true; }
              (lib.mkIf cond { services.nginx.enable = true; })
              (lib.mkDefault { services.demo.enable = true; })
            ]; networking.hostName = "after"; }"#,
            false,
        );
        let services = named(&named(&symbols, "config").children, "services");
        assert_eq!(
            services
                .children
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["openssh", "nginx", "demo"]
        );
        named(
            &named(&symbols, "networking").children,
            "networking.hostName",
        );
    }

    #[test]
    fn gimbal_laptop_and_configuration_keep_assignments_after_plain_wrappers() {
        let laptop = read(
            include_str!("../../tests/fixtures/outline/laptop.nix"),
            false,
        );
        assert_eq!(super::super::count(&laptop), 34);
        fn detail(symbol: &Symbol) -> Option<&str> {
            symbol.detail.as_deref()
        }
        let config = named(&laptop, "config");
        let services = named(&config.children, "services");
        assert_eq!(
            detail(named(&services.children, "services.printing")),
            Some("3 assignments")
        );
        assert_eq!(
            detail(named(&services.children, "services.automatic-timezoned")),
            Some("1 assignment")
        );
        assert_eq!(
            detail(named(&services.children, "services.logind")),
            Some("2 assignments")
        );
        assert_eq!(
            detail(
                named(&config.children, "systemd")
                    .children
                    .iter()
                    .find(|item| item.path == "systemd.sleep")
                    .expect("systemd.sleep")
            ),
            Some("2 assignments")
        );
        assert_eq!(
            detail(named(
                &named(&config.children, "security").children,
                "security.pam"
            )),
            Some("8 assignments")
        );
        assert_eq!(
            detail(named(
                &named(&config.children, "system").children,
                "system.activationScripts"
            )),
            Some("2 assignments")
        );

        let configuration = read(
            include_str!("../../tests/fixtures/outline/configuration.nix"),
            false,
        );
        assert_eq!(
            detail(named(
                &named(&configuration, "gimbal").children,
                "gimbal.swap"
            )),
            Some("3 assignments")
        );
        // The fixture's two origin lines shift the original line 18 to 20.
        let users = named(&configuration, "users");
        assert_eq!(users.selection_range.start.line, 19);
    }

    #[test]
    fn ten_thousand_assignments_fit_the_outline_budget() {
        let mut source = String::from("{\n");
        for index in 0..10_000 {
            writeln!(source, "  services.app{index}.enable = true;").unwrap();
        }
        source.push('}');
        let started = Instant::now();
        let symbols = read(&source, false);
        let elapsed = started.elapsed();
        assert_eq!(symbols[0].children.len(), 10_000);
        eprintln!("10,000 Nix assignments: {elapsed:?}");
        // 50 ms is the budget for the build people run. An unoptimised build takes
        // about four times as long: up to 70 ms on a laptop in a full test run.
        let budget = Duration::from_millis(if cfg!(debug_assertions) { 100 } else { 50 });
        assert!(elapsed < budget, "{elapsed:?}");
    }
}
