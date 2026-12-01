// SPDX-License-Identifier: GPL-3.0-or-later
//! Markdown to Pango markup for the hover, completion-documentation and
//! signature popovers.
//!
//! Server text is never passed to Pango as markup. Every literal run is
//! escaped here, and the only unescaped markup is this module's own tags plus
//! the code highlighter's output, which is built by the UI from escaped text.
//! The converter is pure; the highlighter is a callback so `gt-core` keeps no
//! GTK dependency.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// A code block's text and optional language, as the highlighter wants them.
pub struct CodeBlock<'a> {
    pub language: Option<&'a str>,
    pub text: &'a str,
}

/// Render CommonMark to Pango markup. `highlight` receives each fenced code
/// block and returns markup for its body; return an empty string to use the
/// escaped plain text.
pub fn render(markdown: &str, highlight: &dyn Fn(CodeBlock<'_>) -> String) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(markdown, options);
    let mut renderer = Renderer {
        out: String::new(),
        list_stack: Vec::new(),
        quote_depth: 0,
        in_code: None,
        link: None,
        highlight,
    };
    for event in parser {
        renderer.event(event);
    }
    renderer.finish()
}

/// Escape every character Pango would read as markup.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // A control character is not valid Pango text; a space keeps the
            // word separation a tab stood for.
            '\t' => out.push(' '),
            ch if ch.is_control() && ch != '\n' => {}
            ch => out.push(ch),
        }
    }
    out
}

/// Escape a URL for use as visible text; the same escaping, kept separate so
/// the intent is clear at call sites.
fn escape_url(url: &str) -> String {
    escape(url)
}

struct ListState {
    ordered: bool,
    next: u64,
}

struct LinkState {
    destination: String,
    text: String,
    image: bool,
}

struct Renderer<'a> {
    out: String,
    list_stack: Vec<ListState>,
    quote_depth: usize,
    in_code: Option<(Option<String>, String)>,
    link: Option<LinkState>,
    highlight: &'a dyn Fn(CodeBlock<'_>) -> String,
}

impl Renderer<'_> {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(code) => self.inline_code(&code),
            Event::Html(html) | Event::InlineHtml(html) => self.text(&html),
            Event::SoftBreak => self.line_break(),
            Event::HardBreak => self.line_break(),
            Event::Rule => {
                self.blank();
                self.out.push_str("────────");
                self.blank();
            }
            Event::FootnoteReference(name) => {
                self.inline_text(&format!("[{name}]"));
            }
            Event::TaskListMarker(done) => {
                self.inline_text(if done { "☑ " } else { "☐ " });
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => self.inline_code(&text),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.blank(),
            Tag::Heading { .. } => {
                self.blank();
                self.out.push_str("<b>");
            }
            Tag::BlockQuote(_) => {
                self.blank();
                self.quote_depth += 1;
                self.quote_prefix();
            }
            Tag::CodeBlock(kind) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .filter(|name| !name.is_empty())
                        .map(str::to_string),
                    CodeBlockKind::Indented => None,
                };
                self.blank();
                self.in_code = Some((language, String::new()));
            }
            Tag::List(ordered) => {
                if !self.list_stack.is_empty() {
                    self.out.push('\n');
                }
                self.list_stack.push(ListState {
                    ordered: ordered.is_some(),
                    next: ordered.unwrap_or(1),
                });
            }
            Tag::Item => {
                self.out.push('\n');
                let depth = self.list_stack.len().saturating_sub(1);
                let marker = match self.list_stack.last_mut() {
                    Some(state) if state.ordered => {
                        let number = state.next;
                        state.next += 1;
                        format!("{number}. ")
                    }
                    _ => "• ".to_string(),
                };
                for _ in 0..depth {
                    self.out.push_str("    ");
                }
                self.out.push_str(&marker);
            }
            Tag::Emphasis => self.out.push_str("<i>"),
            Tag::Strong => self.out.push_str("<b>"),
            Tag::Strikethrough => self.out.push_str("<s>"),
            Tag::Link { dest_url, .. } => {
                self.link = Some(LinkState {
                    destination: dest_url.to_string(),
                    text: String::new(),
                    image: false,
                });
            }
            Tag::Image { dest_url, .. } => {
                self.link = Some(LinkState {
                    destination: dest_url.to_string(),
                    text: String::new(),
                    image: true,
                });
            }
            Tag::FootnoteDefinition(name) => {
                self.blank();
                self.inline_text(&format!("[{name}] "));
            }
            Tag::HtmlBlock => self.blank(),
            Tag::Table(_) | Tag::TableHead | Tag::TableRow | Tag::TableCell => {}
            Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::MetadataBlock(_) => {}
            Tag::Superscript => self.out.push_str("<sup>"),
            Tag::Subscript => self.out.push_str("<sub>"),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.blank(),
            TagEnd::Heading(_) => {
                self.out.push_str("</b>");
                self.blank();
            }
            TagEnd::BlockQuote(_) => {
                self.quote_depth = self.quote_depth.saturating_sub(1);
                self.blank();
            }
            TagEnd::CodeBlock => {
                if let Some((language, text)) = self.in_code.take() {
                    let markup = (self.highlight)(CodeBlock {
                        language: language.as_deref(),
                        text: &text,
                    });
                    self.out.push_str("<span font_family=\"monospace\">");
                    if markup.is_empty() {
                        self.out.push_str(&escape(&text));
                    } else {
                        self.out.push_str(&markup);
                    }
                    self.out.push_str("</span>");
                    self.blank();
                }
            }
            TagEnd::List(_) => {
                self.list_stack.pop();
                self.blank();
            }
            TagEnd::Item => self.out.push('\n'),
            TagEnd::Emphasis => self.out.push_str("</i>"),
            TagEnd::Strong => self.out.push_str("</b>"),
            TagEnd::Strikethrough => self.out.push_str("</s>"),
            TagEnd::Link | TagEnd::Image => {
                if let Some(link) = self.link.take() {
                    let label = escape(&link.text);
                    if link.image {
                        self.out.push_str("<i>[image: ");
                        self.out.push_str(&label);
                        self.out.push_str("]</i>");
                    } else {
                        self.out.push_str("<u>");
                        self.out.push_str(&label);
                        self.out.push_str("</u>");
                        if link.destination != link.text && !link.destination.is_empty() {
                            self.out.push_str(" <span size=\"smaller\">(");
                            self.out.push_str(&escape_url(&link.destination));
                            self.out.push_str(")</span>");
                        }
                    }
                }
            }
            TagEnd::FootnoteDefinition => self.blank(),
            TagEnd::HtmlBlock => self.blank(),
            TagEnd::Table | TagEnd::TableHead | TagEnd::TableRow | TagEnd::TableCell => {
                self.out.push('\n')
            }
            TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::MetadataBlock(_) => {}
            TagEnd::Superscript => self.out.push_str("</sup>"),
            TagEnd::Subscript => self.out.push_str("</sub>"),
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, body)) = self.in_code.as_mut() {
            body.push_str(text);
            return;
        }
        if let Some(link) = self.link.as_mut() {
            link.text.push_str(text);
            return;
        }
        let text = text.replace('\n', " ");
        self.inline_text(&text);
    }

    fn inline_text(&mut self, text: &str) {
        if let Some(link) = self.link.as_mut() {
            link.text.push_str(text);
        } else {
            self.out.push_str(&escape(text));
        }
    }

    fn inline_code(&mut self, code: &str) {
        if let Some(link) = self.link.as_mut() {
            link.text.push_str(code);
            return;
        }
        self.out.push_str("<span font_family=\"monospace\">");
        self.out.push_str(&escape(code));
        self.out.push_str("</span>");
    }

    fn line_break(&mut self) {
        if let Some(link) = self.link.as_mut() {
            link.text.push(' ');
        } else {
            self.out.push('\n');
        }
    }

    fn quote_prefix(&mut self) {
        for _ in 0..self.quote_depth {
            self.out.push_str("│ ");
        }
    }

    /// One blank line between blocks, never more, and never at the start.
    fn blank(&mut self) {
        while self.out.ends_with([' ', '\n']) {
            self.out.pop();
        }
        if !self.out.is_empty() {
            self.out.push_str("\n\n");
        }
    }

    fn finish(mut self) -> String {
        while self.out.ends_with([' ', '\n']) {
            self.out.pop();
        }
        // Pango rejects an empty span; an empty document is empty text.
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(markdown: &str) -> String {
        render(markdown, &|block| format!("[{}]", escape(block.text)))
    }

    #[test]
    fn emphasis_strong_code_and_paragraphs_become_pango() {
        let markup = plain("A **bold** and *soft* `code` word.\n\nSecond.");
        assert!(markup.contains("<b>bold</b>"), "{markup}");
        assert!(markup.contains("<i>soft</i>"), "{markup}");
        assert!(
            markup.contains("<span font_family=\"monospace\">code</span>"),
            "{markup}"
        );
        assert!(markup.contains("Second."), "{markup}");
        assert!(markup.contains("\n\n"), "{markup}");
    }

    #[test]
    fn hostile_server_text_is_always_escaped() {
        let markup = plain("<b>not bold</b> & <script>x</script>");
        assert!(!markup.contains("<b>not bold"), "{markup}");
        assert!(markup.contains("&lt;b&gt;not bold&lt;/b&gt;"), "{markup}");
        assert!(markup.contains("&amp;"), "{markup}");
        assert!(markup.contains("&lt;script&gt;"), "{markup}");
    }

    #[test]
    fn a_code_block_goes_through_the_highlighter_and_is_escaped_otherwise() {
        let markdown = "```rust\nlet x = 1 < 2;\n```";
        let markup = render(markdown, &|block| {
            assert_eq!(block.language, Some("rust"));
            assert_eq!(block.text.trim_end(), "let x = 1 < 2;");
            String::new()
        });
        assert!(markup.contains("font_family=\"monospace\""), "{markup}");
        assert!(markup.contains("1 &lt; 2"), "{markup}");
    }

    #[test]
    fn lists_keep_their_bullets_and_numbers() {
        let markup = plain("- one\n- two\n\n1. first\n2. second");
        assert!(markup.contains("• one"), "{markup}");
        assert!(markup.contains("• two"), "{markup}");
        assert!(markup.contains("1. first"), "{markup}");
        assert!(markup.contains("2. second"), "{markup}");
    }

    #[test]
    fn links_show_their_text_and_destination() {
        let markup = plain("See [the docs](https://example.com/a?x=1&y=2).");
        assert!(markup.contains("<u>the docs</u>"), "{markup}");
        assert!(
            markup.contains("(https://example.com/a?x=1&amp;y=2)"),
            "{markup}"
        );
    }

    #[test]
    fn an_unbalanced_angle_bracket_cannot_break_pango() {
        let markup = plain("3 < 4 and 5 > 2 and a lone <");
        assert!(markup.contains("3 &lt; 4"), "{markup}");
        assert!(markup.contains("5 &gt; 2"), "{markup}");
        // The only markup is the converter's own; no raw server tag survives.
        assert!(!markup.contains("< 4"), "{markup}");
    }

    #[test]
    fn an_empty_document_is_an_empty_string() {
        assert_eq!(plain(""), "");
        assert_eq!(plain("   \n\n"), "");
    }
}
