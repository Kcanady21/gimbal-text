// SPDX-License-Identifier: GPL-3.0-or-later
//! The M3b request results, reduced to what the popovers and the buffer need.
//!
//! The client hands the UI a raw `serde_json::Value`; these functions turn it
//! into `lsp-types` values and answer the questions the UI would otherwise
//! answer in widget code: is a completion list incomplete, what does this hover
//! say, where does the active parameter start, and which edits make up one
//! accepted item. All of it is pure and unit-tested.

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, Documentation,
    Hover, HoverContents, MarkedString, ParameterInformation, ParameterLabel, SignatureHelp,
    SignatureInformation, TextEdit,
};
use serde_json::Value;

use super::position::utf16_to_char;

/// A completion response and whether the server wants to be asked again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completions {
    pub items: Vec<CompletionItem>,
    pub incomplete: bool,
}

/// Parse `textDocument/completion`. A `null` result is an empty, complete
/// list; an array is complete unless it cannot be parsed.
pub fn parse_completions(result: Option<&Value>) -> Completions {
    let Some(result) = result else {
        return Completions::default();
    };
    if result.is_null() {
        return Completions::default();
    }
    match serde_json::from_value::<CompletionResponse>(result.clone()) {
        Ok(CompletionResponse::Array(items)) => Completions {
            items,
            incomplete: false,
        },
        Ok(CompletionResponse::List(list)) => Completions {
            items: list.items,
            incomplete: list.is_incomplete,
        },
        Err(_) => Completions::default(),
    }
}

/// A piece of documentation, with the markup the server used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Markup {
    Markdown(String),
    Plain(String),
}

impl Markup {
    pub fn text(&self) -> &str {
        match self {
            Self::Markdown(text) | Self::Plain(text) => text,
        }
    }

    pub fn is_markdown(&self) -> bool {
        matches!(self, Self::Markdown(_))
    }
}

/// Parse `textDocument/hover`. The first non-empty scalar wins; an array's
/// entries are joined with a blank line, as the protocol intends.
pub fn parse_hover(result: Option<&Value>) -> Option<Markup> {
    let result = result?.clone();
    if result.is_null() {
        return None;
    }
    let hover = serde_json::from_value::<Hover>(result).ok()?;
    hover_markup(&hover.contents)
}

fn hover_markup(contents: &HoverContents) -> Option<Markup> {
    match contents {
        HoverContents::Scalar(marked) => marked_string(marked),
        HoverContents::Array(marked) => {
            let mut parts = Vec::new();
            for entry in marked {
                if let Some(markup) = marked_string(entry) {
                    parts.push(markup);
                }
            }
            join_markup(parts)
        }
        HoverContents::Markup(content) => {
            if content.value.is_empty() {
                return None;
            }
            Some(match content.kind {
                lsp_types::MarkupKind::Markdown => Markup::Markdown(content.value.clone()),
                lsp_types::MarkupKind::PlainText => Markup::Plain(content.value.clone()),
            })
        }
    }
}

fn marked_string(marked: &MarkedString) -> Option<Markup> {
    match marked {
        MarkedString::String(text) => (!text.is_empty()).then(|| Markup::Markdown(text.clone())),
        MarkedString::LanguageString(code) => (!code.value.is_empty())
            .then(|| Markup::Markdown(format!("```{}\n{}\n```", code.language, code.value))),
    }
}

fn join_markup(parts: Vec<Markup>) -> Option<Markup> {
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        return parts.into_iter().next();
    }
    let markdown = parts.iter().any(Markup::is_markdown);
    let text = parts
        .into_iter()
        .map(|part| part.text().to_string())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(if markdown {
        Markup::Markdown(text)
    } else {
        Markup::Plain(text)
    })
}

/// Parse `textDocument/signatureHelp`.
pub fn parse_signature_help(result: Option<&Value>) -> Option<SignatureHelp> {
    let result = result?.clone();
    if result.is_null() {
        return None;
    }
    serde_json::from_value::<SignatureHelp>(result).ok()
}

/// The signature help's active signature, clamped to a real entry.
pub fn active_signature(help: &SignatureHelp) -> Option<&SignatureInformation> {
    if help.signatures.is_empty() {
        return None;
    }
    let index = help.active_signature.unwrap_or(0) as usize;
    help.signatures
        .get(index)
        .or_else(|| help.signatures.first())
}

/// The active parameter's index for one signature: the signature's own
/// override first, then the help's `activeParameter`.
pub fn active_parameter(help: &SignatureHelp, signature: &SignatureInformation) -> Option<u32> {
    signature.active_parameter.or(help.active_parameter)
}

/// The three slices of a signature's label around one parameter, in
/// characters. `labelOffsetSupport` gives UTF-16 offsets; a simple label is a
/// substring of the signature, and its position is found here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureParts {
    pub before: String,
    pub parameter: String,
    pub after: String,
}

pub fn signature_parts(label: &str, parameter: &ParameterInformation) -> Option<SignatureParts> {
    match &parameter.label {
        ParameterLabel::LabelOffsets([start, end]) => {
            let line = label;
            let start = utf16_to_char(line, *start);
            let end = utf16_to_char(line, *end).max(start);
            let chars: Vec<char> = line.chars().collect();
            let start = start.min(chars.len());
            let end = end.min(chars.len());
            Some(SignatureParts {
                before: chars[..start].iter().collect(),
                parameter: chars[start..end].iter().collect(),
                after: chars[end..].iter().collect(),
            })
        }
        ParameterLabel::Simple(text) => {
            let start = label.find(text.as_str())?;
            let start = label[..start].chars().count();
            let end = start + text.chars().count();
            let chars: Vec<char> = label.chars().collect();
            Some(SignatureParts {
                before: chars[..start].iter().collect(),
                parameter: chars[start..end].iter().collect(),
                after: chars[end..].iter().collect(),
            })
        }
    }
}

/// The documentation of a hover, completion item, signature or parameter.
pub fn documentation_markup(documentation: &Documentation) -> Markup {
    match documentation {
        Documentation::String(text) => Markup::Markdown(text.clone()),
        Documentation::MarkupContent(content) => match content.kind {
            lsp_types::MarkupKind::Markdown => Markup::Markdown(content.value.clone()),
            lsp_types::MarkupKind::PlainText => Markup::Plain(content.value.clone()),
        },
    }
}

/// One accepted completion item's edits: the main edit first, then the
/// additional ones, all ordered so applying them from the end of the document
/// backwards keeps every earlier range valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemEdits {
    pub main: TextEdit,
    pub additional: Vec<TextEdit>,
    /// The item's `insertTextFormat` is Snippet.
    pub snippet: bool,
}

impl ItemEdits {
    /// Every edit, the additional ones first and in reverse document order.
    /// The caller applies the main edit (or the snippet) last.
    pub fn in_application_order(&self) -> Vec<TextEdit> {
        let mut edits = self.additional.clone();
        edits.sort_by(|left, right| {
            let left = (left.range.start.line, left.range.start.character);
            let right = (right.range.start.line, right.range.start.character);
            right.cmp(&left)
        });
        edits
    }
}

/// Build an item's edits. `default` is the range the client replaces when the
/// server sent neither a `textEdit` nor an `insertText` range: the current
/// word, as the completion context named it.
pub fn item_edits(item: &CompletionItem, default: lsp_types::Range) -> ItemEdits {
    let snippet = item
        .insert_text_format
        .is_some_and(|format| format == lsp_types::InsertTextFormat::SNIPPET);
    let main = match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => edit.clone(),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => TextEdit {
            range: edit.replace,
            new_text: edit.new_text.clone(),
        },
        None => TextEdit {
            range: default,
            new_text: item
                .insert_text
                .clone()
                .unwrap_or_else(|| item.label.clone()),
        },
    };
    ItemEdits {
        main,
        additional: item.additional_text_edits.clone().unwrap_or_default(),
        snippet,
    }
}

/// The text a snippet falls back to when GtkSourceView cannot parse it: every
/// placeholder is replaced by its default text, and literal `$` survives.
pub fn strip_snippet_placeholders(snippet: &str) -> String {
    let chars: Vec<char> = snippet.chars().collect();
    let mut out = String::with_capacity(snippet.len());
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '\\' if index + 1 < chars.len() && matches!(chars[index + 1], '$' | '}' | '\\') => {
                out.push(chars[index + 1]);
                index += 2;
            }
            '$' if index + 1 < chars.len() && chars[index + 1] == '{' => {
                // ${1:default} / ${1|a,b|} / ${1} / ${TM_FILENAME}
                let mut end = index + 2;
                let mut depth = 1;
                while end < chars.len() {
                    match chars[end] {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    end += 1;
                }
                if end >= chars.len() {
                    // Unterminated: keep the rest literally so nothing is lost.
                    out.extend(&chars[index..]);
                    break;
                }
                let body: String = chars[index + 2..end].iter().collect();
                if let Some((_, default)) = body.split_once(':') {
                    out.push_str(&strip_snippet_placeholders(default));
                } else if let Some((_, choices)) = body.split_once('|') {
                    let first = choices
                        .trim_end_matches('|')
                        .split(',')
                        .next()
                        .unwrap_or_default();
                    out.push_str(&strip_snippet_placeholders(first));
                }
                // `${1}` and `${VAR}` contribute nothing.
                index = end + 1;
            }
            '$' if index + 1 < chars.len() && chars[index + 1].is_ascii_digit() => {
                // $1 through $99.
                index += 1;
                while index < chars.len() && chars[index].is_ascii_digit() {
                    index += 1;
                }
            }
            '$' if index + 1 < chars.len()
                && (chars[index + 1].is_ascii_alphabetic() || chars[index + 1] == '_') =>
            {
                // $VAR.
                index += 1;
                while index < chars.len()
                    && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
                {
                    index += 1;
                }
            }
            ch => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

/// The icon GtkSourceView should show for a completion kind. The UI maps
/// these names to its own drawn symbolic icons; the pure table lives here so
/// it is tested without a display.
pub fn kind_icon(kind: Option<CompletionItemKind>) -> &'static str {
    match kind {
        Some(CompletionItemKind::METHOD) | Some(CompletionItemKind::FUNCTION) => "function",
        Some(CompletionItemKind::CONSTRUCTOR) => "constructor",
        Some(CompletionItemKind::FIELD) => "field",
        Some(CompletionItemKind::VARIABLE) => "variable",
        Some(CompletionItemKind::CLASS) | Some(CompletionItemKind::STRUCT) => "class",
        Some(CompletionItemKind::INTERFACE) => "interface",
        Some(CompletionItemKind::MODULE) => "module",
        Some(CompletionItemKind::PROPERTY) => "property",
        Some(CompletionItemKind::ENUM) | Some(CompletionItemKind::ENUM_MEMBER) => "enum",
        Some(CompletionItemKind::KEYWORD) => "keyword",
        Some(CompletionItemKind::SNIPPET) => "snippet",
        Some(CompletionItemKind::CONSTANT) => "constant",
        Some(CompletionItemKind::FILE) | Some(CompletionItemKind::FOLDER) => "file",
        Some(CompletionItemKind::OPERATOR) => "operator",
        Some(CompletionItemKind::TYPE_PARAMETER) => "type",
        Some(CompletionItemKind::COLOR) => "color",
        Some(CompletionItemKind::UNIT) | Some(CompletionItemKind::VALUE) => "value",
        Some(CompletionItemKind::REFERENCE) => "reference",
        Some(CompletionItemKind::EVENT) => "event",
        _ => "text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range};
    use serde_json::json;

    fn range(start: u32, end: u32) -> Range {
        Range::new(Position::new(0, start), Position::new(0, end))
    }

    #[test]
    fn an_incomplete_list_and_a_plain_array_both_parse() {
        let list = json!({
            "isIncomplete": true,
            "items": [{ "label": "alpha" }, { "label": "beta" }],
        });
        let parsed = parse_completions(Some(&list));
        assert!(parsed.incomplete);
        assert_eq!(parsed.items.len(), 2);
        assert_eq!(parsed.items[0].label, "alpha");

        let array = json!([{ "label": "one" }]);
        let parsed = parse_completions(Some(&array));
        assert!(!parsed.incomplete);
        assert_eq!(parsed.items.len(), 1);
        assert!(parse_completions(None).items.is_empty());
        assert!(parse_completions(Some(&Value::Null)).items.is_empty());
    }

    #[test]
    fn hover_accepts_markdown_plaintext_and_a_code_block() {
        let markdown = json!({ "contents": { "kind": "markdown", "value": "**hi**" } });
        assert_eq!(
            parse_hover(Some(&markdown)),
            Some(Markup::Markdown("**hi**".to_string()))
        );
        let plain = json!({ "contents": { "kind": "plaintext", "value": "hi" } });
        assert_eq!(
            parse_hover(Some(&plain)),
            Some(Markup::Plain("hi".to_string()))
        );
        let scalar = json!({ "contents": "just text" });
        assert_eq!(
            parse_hover(Some(&scalar)),
            Some(Markup::Markdown("just text".to_string()))
        );
        let block = json!({ "contents": { "language": "rust", "value": "let x = 1;" } });
        let parsed = parse_hover(Some(&block)).expect("a code block is content");
        assert_eq!(parsed.text(), "```rust\nlet x = 1;\n```");
    }

    #[test]
    fn a_multi_byte_signature_splits_at_utf16_offsets() {
        // "fn café(x: 你好, y: i32)": "fn café(" is 8 UTF-16 units, and
        // "x: 你好" is 5, so the first parameter spans 8..13.
        let label = "fn café(x: 你好, y: i32)";
        let parameter = ParameterInformation {
            label: ParameterLabel::LabelOffsets([8, 13]),
            documentation: None,
        };
        let parts = signature_parts(label, &parameter).expect("offsets in range");
        assert_eq!(parts.before, "fn café(");
        assert_eq!(parts.parameter, "x: 你好");
        assert_eq!(parts.after, ", y: i32)");
    }

    #[test]
    fn a_simple_parameter_label_is_found_inside_the_signature() {
        let label = "fn greet(name: &str, loud: bool)";
        let parameter = ParameterInformation {
            label: ParameterLabel::Simple("loud: bool".to_string()),
            documentation: None,
        };
        let parts = signature_parts(label, &parameter).expect("label is a substring");
        assert_eq!(parts.before, "fn greet(name: &str, ");
        assert_eq!(parts.parameter, "loud: bool");
        assert_eq!(parts.after, ")");
    }

    #[test]
    fn the_active_parameter_prefers_the_signature_override() {
        let help = SignatureHelp {
            signatures: vec![SignatureInformation {
                label: "f(a, b)".to_string(),
                documentation: None,
                parameters: None,
                active_parameter: Some(1),
            }],
            active_signature: Some(0),
            active_parameter: Some(0),
        };
        let signature = active_signature(&help).expect("one signature");
        assert_eq!(active_parameter(&help, signature), Some(1));
    }

    #[test]
    fn accepting_an_item_sorts_additional_edits_backwards() {
        let item = CompletionItem {
            label: "print".to_string(),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: range(2, 5),
                new_text: "println!".to_string(),
            })),
            additional_text_edits: Some(vec![
                TextEdit {
                    range: Range::new(Position::new(0, 0), Position::new(1, 0)),
                    new_text: "use std::io;\n".to_string(),
                },
                TextEdit {
                    range: Range::new(Position::new(5, 0), Position::new(5, 0)),
                    new_text: "tail".to_string(),
                },
            ]),
            ..CompletionItem::default()
        };
        let edits = item_edits(&item, range(0, 0));
        assert_eq!(edits.main.new_text, "println!");
        let order = edits.in_application_order();
        assert_eq!(order[0].range.start.line, 5);
        assert_eq!(order[1].range.start.line, 0);
        assert!(!edits.snippet);
    }

    #[test]
    fn an_item_without_an_edit_replaces_the_default_word() {
        let item = CompletionItem {
            label: "value".to_string(),
            insert_text: Some("v".to_string()),
            ..CompletionItem::default()
        };
        let edits = item_edits(&item, range(3, 6));
        assert_eq!(edits.main.new_text, "v");
        assert_eq!(edits.main.range.start.character, 3);
    }

    #[test]
    fn a_snippet_falls_back_to_its_defaults() {
        let snippet = "fn ${1:name}(${2:arg}: ${3:i32}) {\n\t$0\n}";
        assert_eq!(
            strip_snippet_placeholders(snippet),
            "fn name(arg: i32) {\n\t\n}"
        );
        assert_eq!(strip_snippet_placeholders("echo $1 $2"), "echo  ");
        assert_eq!(strip_snippet_placeholders("price \\$5"), "price $5");
        assert_eq!(strip_snippet_placeholders("${1|a,b|}"), "a");
        assert_eq!(strip_snippet_placeholders("${TM_FILENAME}"), "");
        assert_eq!(strip_snippet_placeholders("plain"), "plain");
    }

    #[test]
    fn every_kind_has_an_icon_name() {
        assert_eq!(kind_icon(Some(CompletionItemKind::FUNCTION)), "function");
        assert_eq!(kind_icon(Some(CompletionItemKind::SNIPPET)), "snippet");
        assert_eq!(kind_icon(Some(CompletionItemKind::KEYWORD)), "keyword");
        assert_eq!(kind_icon(None), "text");
    }
}
