// SPDX-License-Identifier: GPL-3.0-or-later
//! M3b: the language server's completion provider for GtkSourceView.
//!
//! The provider sends `textDocument/completion` for the word at the cursor,
//! cancels the previous request when a new one starts, and maps the result to
//! `GtkSourceCompletionProposal`s. Accepting an item is the window's job: it
//! owns the buffer, the user-action wrapper and the snippet support.
//!
//! `populate_future` is the async half of GtkSourceView's provider interface;
//! it awaits the JSON-RPC response without blocking the GTK loop. The list is
//! filtered locally when the server says it is complete, and re-requested when
//! it says `isIncomplete`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::Weak;
use std::time::Duration;

use glib::subclass::prelude::*;
use gtk::glib;
use gtk::prelude::*;

use crate::window::{Document, EditorWindow, Tab};
use gt_core::lsp::ClientId;
use gt_core::lsp::requests::{self, Markup};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, InsertTextFormat, Position, Range,
};

const PROVIDER_PRIORITY: i32 = 100;

/// Where a server's answer to a completion arrives. It closes when the
/// question is taken back, or the server or the window goes.
pub(crate) type CompletionAnswer = async_channel::Receiver<Option<serde_json::Value>>;

// ----- the proposal -------------------------------------------------------

mod proposal_imp {
    use super::*;

    #[derive(Default)]
    pub struct Proposal {
        pub item: RefCell<Option<CompletionItem>>,
        pub json: RefCell<serde_json::Value>,
        pub documentation: RefCell<Option<Markup>>,
        pub requested: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Proposal {
        const NAME: &'static str = "GtLspCompletionProposal";
        type Type = super::Proposal;
        type ParentType = glib::Object;
        type Interfaces = (sourceview5::CompletionProposal,);
    }

    impl ObjectImpl for Proposal {}
    impl sourceview5::subclass::prelude::CompletionProposalImpl for Proposal {}
}

glib::wrapper! {
    /// One server completion item, plus the documentation `resolve` fills in.
    pub struct Proposal(ObjectSubclass<proposal_imp::Proposal>)
        @implements sourceview5::CompletionProposal;
}

impl Proposal {
    fn new(item: CompletionItem) -> Self {
        let json = serde_json::to_value(&item).unwrap_or(serde_json::Value::Null);
        let documentation = item
            .documentation
            .as_ref()
            .map(requests::documentation_markup);
        let object: Self = glib::Object::builder().build();
        let imp = object.imp();
        *imp.item.borrow_mut() = Some(item);
        *imp.json.borrow_mut() = json;
        *imp.documentation.borrow_mut() = documentation;
        object
    }

    fn item(&self) -> Option<CompletionItem> {
        self.imp().item.borrow().clone()
    }
}

// ----- the provider -------------------------------------------------------

mod provider_imp {
    use super::*;

    pub struct Provider {
        pub ui: RefCell<Weak<EditorWindow>>,
        pub tab: RefCell<Weak<Tab>>,
        pub doc: RefCell<Weak<Document>>,
        pub last: Cell<Option<(ClientId, i64)>>,
        /// One rasterised glyph per kind; the popup asks for many rows at once.
        pub icons: RefCell<HashMap<&'static str, gtk::gdk::Texture>>,
        /// The theme accent, read once per provider rather than per cell.
        pub accent: RefCell<Option<String>>,
    }

    impl Default for Provider {
        fn default() -> Self {
            Self {
                ui: RefCell::new(Weak::new()),
                tab: RefCell::new(Weak::new()),
                doc: RefCell::new(Weak::new()),
                last: Cell::new(None),
                icons: RefCell::new(HashMap::new()),
                accent: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Provider {
        const NAME: &'static str = "GtLspCompletionProvider";
        type Type = super::Provider;
        type ParentType = glib::Object;
        type Interfaces = (sourceview5::CompletionProvider,);
    }

    impl ObjectImpl for Provider {}

    impl sourceview5::subclass::prelude::CompletionProviderImpl for Provider {
        fn title(&self) -> Option<glib::GString> {
            Some("Language Server".into())
        }

        fn priority(&self, _context: &sourceview5::CompletionContext) -> i32 {
            PROVIDER_PRIORITY
        }

        fn is_trigger(&self, _iter: &gtk::TextIter, ch: char) -> bool {
            let (Some(ui), Some(doc)) = (self.ui.borrow().upgrade(), self.doc.borrow().upgrade())
            else {
                return false;
            };
            if !ui.completion_as_you_type() {
                return false;
            }
            let features = doc
                .lsp_client()
                .map(|client| ui.state().lsp.borrow().features(client))
                .unwrap_or_default();
            features.is_completion_trigger(ch)
        }

        fn populate_future(
            &self,
            context: &sourceview5::CompletionContext,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<gio::ListModel, glib::Error>> + 'static>>
        {
            let context = context.clone();
            let this = self.obj().clone();
            Box::pin(async move {
                let word = context.word().to_string();
                let asked = completion_position(&context)
                    .and_then(|position| this.ask_server(position, &word));
                let Some((id, receiver)) = asked else {
                    return Ok(empty_model());
                };
                let list = this.list(&word, id, receiver).await;
                #[cfg(debug_assertions)]
                this.accept_for_test(&context, &list);
                Ok(list.upcast())
            })
        }

        fn display(
            &self,
            context: &sourceview5::CompletionContext,
            proposal: &sourceview5::CompletionProposal,
            cell: &sourceview5::CompletionCell,
        ) {
            let Some(proposal) = proposal.downcast_ref::<Proposal>() else {
                return;
            };
            let item = proposal.imp().item.borrow();
            let Some(item) = item.as_ref() else {
                return;
            };
            match cell.column() {
                sourceview5::CompletionColumn::Icon => {
                    let Some(ui) = self.ui.borrow().upgrade() else {
                        return;
                    };
                    cell.add_css_class("gl-completion-icon");
                    let kind = requests::kind_icon(item.kind);
                    if let Some(texture) = self.icons.borrow().get(kind) {
                        cell.set_paintable(texture);
                        return;
                    }
                    let size = crate::look::tokens::scaled(
                        crate::look::tokens::TEXT_ROW,
                        ui.state().scale(),
                    );
                    let accent = {
                        let mut accent = self.accent.borrow_mut();
                        accent
                            .get_or_insert_with(|| ui.state().look.diagnostic_palette().2.to_hex())
                            .clone()
                    };
                    if let Some(pixbuf) = kind_pixbuf(item.kind, &accent, size.max(12)) {
                        #[allow(deprecated)]
                        let texture = gtk::gdk::Texture::for_pixbuf(&pixbuf);
                        self.icons.borrow_mut().insert(kind, texture.clone());
                        cell.set_paintable(&texture);
                    } else {
                        cell.set_icon_name("text-x-generic-symbolic");
                    }
                }
                sourceview5::CompletionColumn::Before => cell.set_text(None),
                sourceview5::CompletionColumn::TypedText => {
                    let label = &item.label;
                    let query = glib::casefold(context.word());
                    if !query.is_empty()
                        && let Some(attrs) = sourceview5::Completion::fuzzy_highlight(label, &query)
                    {
                        cell.set_text_with_attributes(label, &attrs);
                    } else {
                        cell.set_text(Some(label));
                    }
                }
                sourceview5::CompletionColumn::After => {
                    // rust-analyzer can send the enum variant name as its detail.
                    let detail = item
                        .detail
                        .as_deref()
                        .filter(|detail| *detail != item.label);
                    cell.add_css_class("gl-completion-detail");
                    cell.set_text(detail);
                }
                sourceview5::CompletionColumn::Comment => {
                    let description = item
                        .label_details
                        .as_ref()
                        .and_then(|details| details.description.as_deref())
                        .filter(|description| {
                            *description != item.label
                                && Some(*description) != item.detail.as_deref()
                        });
                    cell.set_text(description);
                }
                sourceview5::CompletionColumn::Details => {
                    let (Some(ui), Some(doc)) =
                        (self.ui.borrow().upgrade(), self.doc.borrow().upgrade())
                    else {
                        return;
                    };
                    let markup = proposal.imp().documentation.borrow().clone();
                    if let Some(markup) = markup {
                        cell.set_markup(&crate::doc_markup::pango(&ui, &markup));
                    } else if !proposal.imp().requested.get() {
                        let features = doc
                            .lsp_client()
                            .map(|client| ui.state().lsp.borrow().features(client))
                            .unwrap_or_default();
                        if features.completion_resolve {
                            proposal.imp().requested.set(true);
                            let json = proposal.imp().json.borrow().clone();
                            if let Some(client) = doc.lsp_client()
                                && let Some(receiver) = ui.request_resolve(client, json)
                            {
                                let weak = proposal.downgrade();
                                glib::MainContext::default().spawn_local(async move {
                                    if let Ok(value) = receiver.recv().await
                                        && let Some(proposal) = weak.upgrade()
                                        && let Ok(item) =
                                            serde_json::from_value::<CompletionItem>(value)
                                    {
                                        *proposal.imp().documentation.borrow_mut() = item
                                            .documentation
                                            .as_ref()
                                            .map(requests::documentation_markup);
                                    }
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        fn activate(
            &self,
            context: &sourceview5::CompletionContext,
            proposal: &sourceview5::CompletionProposal,
        ) {
            let (Some(ui), Some(tab)) = (self.ui.borrow().upgrade(), self.tab.borrow().upgrade())
            else {
                return;
            };
            let Some(proposal) = proposal.downcast_ref::<Proposal>() else {
                return;
            };
            let Some(item) = proposal.item() else {
                return;
            };
            let Some(range) = completion_range(context) else {
                return;
            };
            ui.accept_completion(&tab, &item, range);
        }
    }
}

glib::wrapper! {
    pub struct Provider(ObjectSubclass<provider_imp::Provider>)
        @implements sourceview5::CompletionProvider;
}

impl Provider {
    pub(crate) fn new(ui: &std::rc::Rc<EditorWindow>, tab: &std::rc::Rc<Tab>) -> Self {
        let object: Self = glib::Object::builder().build();
        let imp = object.imp();
        *imp.ui.borrow_mut() = std::rc::Rc::downgrade(ui);
        *imp.tab.borrow_mut() = std::rc::Rc::downgrade(tab);
        *imp.doc.borrow_mut() = std::rc::Rc::downgrade(&tab.document());
        object
    }

    /// Ask the document's server for completions at `position`, and take back
    /// the question before it.
    pub(crate) fn ask_server(
        &self,
        position: serde_json::Value,
        word: &str,
    ) -> Option<(i64, CompletionAnswer)> {
        let imp = self.imp();
        let ui = imp.ui.borrow().upgrade()?;
        let doc = imp.doc.borrow().upgrade()?;
        let (client, uri) = (doc.lsp_client()?, doc.lsp_uri()?);
        if !doc.lsp_open() || !ui.state().lsp.borrow().features(client).completion {
            return None;
        }
        if let Some((old_client, old_id)) = imp.last.get() {
            ui.cancel_request(old_client, old_id);
        }
        crate::log_verbose!(
            "completion",
            "asking for {word:?} at {}:{}",
            position["line"],
            position["character"]
        );
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position,
            "context": { "triggerKind": 1 },
        });
        let (id, receiver) = ui.request_completion(client, params)?;
        imp.last.set(Some((client, id)));
        Some((id, receiver))
    }

    /// Wait for the server's answer and make the list of it.
    ///
    /// The window owns the other end of this wait. So nothing here may hold
    /// the window, or a server that never answers keeps it.
    pub(crate) async fn list(
        &self,
        word: &str,
        id: i64,
        answer: CompletionAnswer,
    ) -> gio::ListStore {
        let value = answer.recv().await.ok().flatten();
        let parsed = requests::parse_completions(value.as_ref());
        let typed = word.to_lowercase();
        let mut items = parsed.items;
        if !parsed.incomplete && !typed.is_empty() {
            items.retain(|item| {
                let haystack = item.filter_text.as_deref().unwrap_or(&item.label);
                sourceview5::Completion::fuzzy_match(Some(haystack), &typed).is_some()
            });
        }
        items.sort_by(|left, right| {
            let left_key = (
                left.sort_text.as_deref().unwrap_or(&left.label),
                &left.label,
            );
            let right_key = (
                right.sort_text.as_deref().unwrap_or(&right.label),
                &right.label,
            );
            left_key.cmp(&right_key)
        });
        let labels: Vec<String> = items
            .iter()
            .take(10)
            .map(|item| item.label.clone())
            .collect();
        let store = gio::ListStore::new::<Proposal>();
        for item in items {
            store.append(&Proposal::new(item));
        }
        crate::log_verbose!(
            "completion",
            "id {id}: {} suggestion(s), incomplete {} {labels:?}",
            store.n_items(),
            parsed.incomplete
        );
        store
    }

    /// `GIMBAL_TEXT_TEST_COMPLETE=<label>` accepts that suggestion at once.
    #[cfg(debug_assertions)]
    fn accept_for_test(&self, context: &sourceview5::CompletionContext, list: &gio::ListStore) {
        let Ok(label) = std::env::var("GIMBAL_TEXT_TEST_COMPLETE") else {
            return;
        };
        let item = (0..list.n_items())
            .filter_map(|index| list.item(index).and_downcast::<Proposal>())
            .filter_map(|proposal| proposal.item())
            .find(|item| !label.is_empty() && item.label == label);
        if let Some(item) = item
            && let Some(ui) = self.imp().ui.borrow().upgrade()
            && let Some(tab) = self.imp().tab.borrow().upgrade()
            && let Some(range) = completion_range(context)
        {
            ui.accept_completion(&tab, &item, range);
        }
    }

    /// The last completion this provider asked for, answered or not.
    pub(crate) fn last_request(&self) -> Option<(ClientId, i64)> {
        self.imp().last.get()
    }
}

fn empty_model() -> gio::ListModel {
    gio::ListStore::new::<Proposal>().upcast()
}

/// The completion range and LSP position for this context: the word
/// GtkSourceView selected, with both ends as UTF-16 columns.
fn completion_position(context: &sourceview5::CompletionContext) -> Option<serde_json::Value> {
    let range = completion_range(context)?;
    Some(serde_json::json!({
        "line": range.end.line,
        "character": range.end.character,
    }))
}

fn completion_range(context: &sourceview5::CompletionContext) -> Option<Range> {
    let buffer = context.buffer()?;
    let (start, end) = context.bounds()?;
    let start_line = start.line().max(0) as u32;
    let end_line = end.line().max(0) as u32;
    let start_prefix = buffer.text(&buffer.iter_at_line(start.line())?, &start, false);
    let end_prefix = buffer.text(&buffer.iter_at_line(end.line())?, &end, false);
    let start_character = start_prefix.encode_utf16().count() as u32;
    let end_character = end_prefix.encode_utf16().count() as u32;
    Some(Range::new(
        Position::new(start_line, start_character),
        Position::new(end_line, end_character),
    ))
}

/// A small themed SVG glyph for one completion kind, rasterised to the
/// paintable a `GtkSourceCompletionCell` takes.
pub fn kind_pixbuf(
    kind: Option<CompletionItemKind>,
    color: &str,
    size: i32,
) -> Option<gdk_pixbuf::Pixbuf> {
    let name = requests::kind_icon(kind);
    let glyph = match name {
        "function" | "constructor" => "ƒ",
        "variable" | "value" => "𝑥",
        "field" => "▫",
        "keyword" => "K",
        "snippet" => "{}",
        "class" | "interface" | "struct" => "◯",
        "module" => "▤",
        "enum" => "≡",
        "constant" => "◆",
        "property" => "▪",
        "file" => "▣",
        "operator" => "±",
        "type" => "T",
        "color" => "◼",
        "event" => "↯",
        "reference" => "↗",
        _ => "•",
    };
    let glyph = match glyph {
        "&" => "&amp;",
        "<" => "&lt;",
        ">" => "&gt;",
        other => other,
    };
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\">\
         <text x=\"8\" y=\"12.5\" text-anchor=\"middle\" font-family=\"monospace\" \
         font-size=\"12\" fill=\"{color}\">{glyph}</text></svg>"
    );
    let loader = gdk_pixbuf::PixbufLoader::with_mime_type("image/svg+xml").ok()?;
    loader.set_size(size, size);
    loader.write(svg.as_bytes()).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

/// The text an accepted item inserts, kept pure for the window and its tests.
pub fn insertion_text(item: &CompletionItem) -> (String, bool) {
    let snippet = item
        .insert_text_format
        .is_some_and(|format| format == InsertTextFormat::SNIPPET);
    let text = match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => edit.new_text.clone(),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => edit.new_text.clone(),
        None => item
            .insert_text
            .clone()
            .unwrap_or_else(|| item.label.clone()),
    };
    (text, snippet)
}

/// The delay helper Settings uses: a real pause, so a burst of keystrokes
/// sends one request.
pub fn debounce_delay(configured: i64) -> Duration {
    Duration::from_millis(configured.clamp(0, 5_000) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn display_binds_the_label_and_detail_once() {
        use lsp_types::CompletionItemLabelDetails;
        use sourceview5::CompletionColumn::{After, Before, Comment, Details, Icon, TypedText};
        use sourceview5::prelude::{CompletionProviderExt, ViewExt};

        let view = sourceview5::View::new();
        let context = sourceview5::CompletionContext::builder()
            .completion(&view.completion())
            .build();
        let provider: Provider = glib::Object::builder().build();
        let proposal = Proposal::new(CompletionItem {
            label: "format_value".to_string(),
            detail: Some("fn(i32) -> String".to_string()),
            label_details: Some(CompletionItemLabelDetails {
                detail: Some("(value)".to_string()),
                description: Some("scratch::formatting".to_string()),
            }),
            ..CompletionItem::default()
        });
        let cells = [Icon, Before, TypedText, After, Comment, Details].map(|column| {
            sourceview5::CompletionCell::builder()
                .column(column)
                .build()
        });
        let bind = |proposal: &Proposal| {
            for cell in &cells {
                provider.display(&context, proposal, cell);
            }
            cells.each_ref().map(|cell| {
                cell.widget()
                    .and_downcast::<gtk::Label>()
                    .map(|label| label.text().to_string())
                    .unwrap_or_default()
            })
        };
        assert_eq!(
            bind(&proposal),
            [
                "",
                "",
                "format_value",
                "fn(i32) -> String",
                "scratch::formatting",
                "",
            ]
        );
        assert!(cells[3].has_css_class("gl-completion-detail"));

        let repeated_label =
            Proposal::new(CompletionItem::new_simple("None".into(), "None".into()));
        assert_eq!(bind(&repeated_label), ["", "", "None", "", "", ""]);

        let repeated_detail = Proposal::new(CompletionItem {
            label: "value".to_string(),
            detail: Some("String".to_string()),
            label_details: Some(CompletionItemLabelDetails {
                detail: None,
                description: Some("String".to_string()),
            }),
            ..CompletionItem::default()
        });
        assert_eq!(bind(&repeated_detail), ["", "", "value", "String", "", ""]);
    }

    #[test]
    fn an_item_with_text_edit_inserts_that_text() {
        use lsp_types::TextEdit as LspTextEdit;
        let item = CompletionItem {
            label: "x".to_string(),
            text_edit: Some(CompletionTextEdit::Edit(LspTextEdit {
                range: Range::new(Position::new(0, 0), Position::new(0, 1)),
                new_text: "hello".to_string(),
            })),
            ..CompletionItem::default()
        };
        assert_eq!(insertion_text(&item), ("hello".to_string(), false));
    }

    #[test]
    fn a_snippet_item_is_flagged_as_one() {
        let item = CompletionItem {
            label: "fn".to_string(),
            insert_text: Some("fn ${1:name}()".to_string()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..CompletionItem::default()
        };
        assert_eq!(insertion_text(&item), ("fn ${1:name}()".to_string(), true));
    }

    #[test]
    fn the_debounce_is_clamped() {
        assert_eq!(debounce_delay(150), Duration::from_millis(150));
        assert_eq!(debounce_delay(-1), Duration::from_millis(0));
        assert_eq!(debounce_delay(99_999), Duration::from_millis(5_000));
    }
}
