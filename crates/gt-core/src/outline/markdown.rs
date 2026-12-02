// SPDX-License-Identifier: GPL-3.0-or-later

use lsp_types::{Position, Range, SymbolKind};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use super::{Lines, Symbol};

pub(super) fn read(text: &str) -> Vec<Symbol> {
    let lines = Lines::new(text);
    let mut roots = Vec::new();
    let mut sections: Vec<(u8, Symbol)> = Vec::new();
    let mut heading = None;
    for (event, span) in Parser::new_ext(text, crate::markdown::parser_options()).into_offset_iter()
    {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                close(
                    &mut sections,
                    &mut roots,
                    level as u8,
                    Position::new(lines.position(span.start).line, 0),
                );
                heading = Some((level as u8, span, String::new(), None));
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, span, name, selection)) = heading.take() {
                    if name.trim().is_empty() {
                        continue;
                    }
                    let selection = selection.unwrap_or(span.start..span.start);
                    let range = Range::new(
                        Position::new(lines.position(span.start).line, 0),
                        lines.position(text.len()),
                    );
                    let mut symbol = Symbol::new(
                        name.clone(),
                        name,
                        SymbolKind::STRING,
                        range,
                        lines.range(selection.start, selection.end),
                    );
                    symbol.detail = Some(format!("H{level}"));
                    sections.push((level, symbol));
                }
            }
            item => {
                if let Some((_, _, name, selection)) = &mut heading {
                    match item {
                        Event::Text(part) | Event::Code(part) => {
                            name.push_str(&part);
                            let selection = selection.get_or_insert(span.clone());
                            // Keep the selection on the heading's opening line.
                            if lines.position(selection.start).line == lines.position(span.end).line
                            {
                                selection.end = span.end;
                            }
                        }
                        Event::SoftBreak | Event::HardBreak => name.push(' '),
                        _ => {}
                    }
                }
            }
        }
    }
    close(&mut sections, &mut roots, 0, lines.position(text.len()));
    roots
}

fn close(sections: &mut Vec<(u8, Symbol)>, roots: &mut Vec<Symbol>, next_level: u8, end: Position) {
    while sections
        .last()
        .is_some_and(|(level, _)| *level >= next_level)
    {
        let (_, mut symbol) = sections.pop().expect("section exists");
        symbol.range.end = end;
        if let Some((_, parent)) = sections.last_mut() {
            parent.children.push(symbol);
        } else {
            roots.push(symbol);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_atx_setext_and_fences_use_commonmark_ranges() {
        let source = "# Start\n\n### Café 😀\n\n```sh\n# ignored\n```\n\nChild *Setext*\n-------------\nbody\n\nNext\n====\n\n#\n";
        let outline = read(source);
        assert_eq!(
            outline
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["Start", "Next"]
        );
        assert!(outline.iter().all(|item| !item.name.trim().is_empty()));
        let children = &outline[0].children;
        assert_eq!(
            children
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["Café 😀", "Child Setext"]
        );
        assert_eq!(children[0].selection_range.end, Position::new(2, 11));
        assert_eq!(children[0].range.end, Position::new(8, 0));
        assert_eq!(children[1].range.end, Position::new(12, 0));
        assert!(read("").is_empty());
    }
}
