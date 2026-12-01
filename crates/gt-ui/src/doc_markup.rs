// SPDX-License-Identifier: GPL-3.0-or-later
//! Server Markdown rendered as Pango markup for the hover, completion and
//! signature popovers.
//!
//! `gt-core::markdown_pango` does the parsing and escaping. This module adds
//! the one GTK piece: a code block is coloured by GtkSourceView's current
//! scheme through a hidden buffer, exactly as the Markdown preview colours its
//! blocks in M2f.

use sourceview5::prelude::*;

use crate::window::EditorWindow;
use gt_core::lsp::Markup;
use gt_core::markdown_pango::{self, CodeBlock};

/// Render server documentation for a Pango label.
pub fn pango(ui: &EditorWindow, markup: &Markup) -> String {
    match markup {
        Markup::Plain(text) => markdown_pango::escape(text),
        Markup::Markdown(text) => markdown_pango::render(text, &|block| highlight(ui, block)),
    }
}

fn highlight(ui: &EditorWindow, block: CodeBlock<'_>) -> String {
    let Some(language) = block.language else {
        return String::new();
    };
    let Some(language) = sourceview5::LanguageManager::default().language(language) else {
        return String::new();
    };
    let buffer = sourceview5::Buffer::new(None);
    buffer.set_highlight_syntax(true);
    buffer.set_language(Some(&language));
    let scheme = ui.state().look.style_scheme();
    buffer.set_style_scheme(scheme.as_ref());
    buffer.set_text(block.text);
    let start = buffer.start_iter();
    let end = buffer.end_iter();
    buffer.ensure_highlight(&start, &end);
    walk_tags(&start, &end)
}

fn walk_tags(start: &gtk::TextIter, end: &gtk::TextIter) -> String {
    let mut out = String::new();
    let mut iter = *start;
    let mut open = false;
    let mut current = String::new();
    while iter.offset() < end.offset() {
        let style = style_at(&iter);
        if style != current {
            if open {
                out.push_str("</span>");
                open = false;
            }
            if !style.is_empty() {
                out.push_str("<span ");
                out.push_str(&style);
                out.push('>');
                open = true;
            }
            current = style;
        }
        let mut bytes = [0u8; 4];
        out.push_str(&markdown_pango::escape(iter.char().encode_utf8(&mut bytes)));
        if !iter.forward_char() {
            break;
        }
    }
    if open {
        out.push_str("</span>");
    }
    out
}

fn style_at(iter: &gtk::TextIter) -> String {
    let mut colour = None;
    for tag in iter.tags() {
        if colour.is_none() {
            colour = tag.foreground_rgba().map(|rgba| {
                format!(
                    "#{:02x}{:02x}{:02x}",
                    (rgba.red() * 255.0).round() as u8,
                    (rgba.green() * 255.0).round() as u8,
                    (rgba.blue() * 255.0).round() as u8,
                )
            });
        }
    }
    match colour {
        Some(colour) if colour.starts_with('#') => format!("foreground=\"{colour}\""),
        _ => String::new(),
    }
}
