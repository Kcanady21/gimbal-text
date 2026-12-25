// SPDX-License-Identifier: GPL-3.0-or-later
//! Keep the Outline page in step with the focused document and its server.

use gt_core::outline::{self, Fallback, Symbol};
use serde_json::json;

use super::*;

const EDIT_DELAY: Duration = Duration::from_millis(500);
const CURSOR_DELAY: Duration = Duration::from_millis(150);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(PartialEq, Eq)]
struct Context {
    tab: u64,
    path: Option<PathBuf>,
    fallback: Option<Fallback>,
    server: Option<(ClientId, u64)>,
}

#[derive(Default)]
pub(super) struct OutlineState {
    context: RefCell<Option<Context>>,
    revision: Cell<Option<u64>>,
    request: Cell<Option<i64>>,
    edit: RefCell<Option<glib::SourceId>>,
    cursor: RefCell<Option<glib::SourceId>>,
}

impl EditorWindow {
    fn outline_context(&self) -> Option<(Context, Rc<Tab>)> {
        if self.sidebar_collapsed.get() || !self.sidebar.showing_outline() {
            return None;
        }
        let tab = self
            .current_tab()
            .filter(|tab| tab.loaded.get() && !tab.loading.get())?;
        let path = tab.path.borrow().clone();
        let fallback =
            tab.language.borrow().as_ref().and_then(|language| {
                Fallback::for_language(language.id().as_str(), path.as_deref())
            });
        // Nix files keep the editor's outline even with nixd running.
        let ask_server = !fallback.is_some_and(Fallback::preferred_over_server);
        let server = {
            let doc = tab.lsp.borrow();
            doc.client
                .filter(|_| ask_server)
                .filter(|&client| {
                    let manager = self.state.lsp.borrow();
                    doc.open
                        && manager.state(client) == ClientState::Ready
                        && manager.features(client).document_symbol
                })
                .map(|client| (client, doc.epoch))
        };
        Some((
            Context {
                tab: tab.id,
                path,
                fallback,
                server,
            },
            tab,
        ))
    }

    pub(crate) fn outline_sync(self: &Rc<Self>) {
        let next = self.outline_context().map(|(context, _)| context);
        let previous = self.outline.context.replace(next);
        let changed = {
            let next = self.outline.context.borrow();
            if *next == previous {
                return;
            }
            match (next.as_ref(), previous.as_ref()) {
                (Some(next), Some(previous)) => {
                    next.tab != previous.tab || next.path != previous.path
                }
                _ => true,
            }
        };
        self.outline_cancel();
        if changed {
            self.outline.revision.set(None);
            self.sidebar.outline_page.set_symbols(None, Vec::new());
        }
        self.outline_refresh();
    }

    pub(super) fn outline_cancel(&self) {
        if let Some(id) = self.outline.request.take() {
            self.cancel_code_request(id);
        }
        for timer in [&self.outline.edit, &self.outline.cursor] {
            if let Some(timer) = timer.borrow_mut().take() {
                timer.remove();
            }
        }
    }

    pub(super) fn outline_edited(self: &Rc<Self>, doc: &Rc<Document>) {
        if self.outline.context.borrow().is_none()
            || !self
                .current_tab()
                .is_some_and(|tab| Rc::ptr_eq(doc, &tab.doc))
        {
            return;
        }
        self.outline_cancel();
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(EDIT_DELAY, move || {
            if let Some(ui) = weak.upgrade() {
                ui.outline.edit.borrow_mut().take();
                ui.outline_refresh();
            }
        });
        *self.outline.edit.borrow_mut() = Some(source);
    }

    fn outline_refresh(self: &Rc<Self>) {
        let Some((context, tab)) = self.outline_context() else {
            return;
        };
        let revision = tab.revision.get();
        if let Some((client, _)) = context.server
            && let Some(uri) = tab.lsp_uri()
        {
            self.flush_lsp_changes(&tab.doc);
            let params = json!({ "textDocument": { "uri": uri } });
            let name = tab.lsp.borrow().server_name.clone();
            let request = self.code_request(
                client,
                "textDocument/documentSymbol",
                params,
                REQUEST_TIMEOUT,
                Box::new(move |ui, reply| {
                    ui.outline.request.set(None);
                    if !ui.outline_context().is_some_and(|(current, tab)| {
                        current == context && tab.revision.get() == revision
                    }) {
                        return;
                    }
                    let symbols = match reply {
                        Some(Ok(result)) => match outline::from_lsp(result, &uri) {
                            Ok(symbols) => symbols,
                            Err(error) => {
                                crate::log!("outline", "{name} returned invalid symbols: {error}");
                                Vec::new()
                            }
                        },
                        Some(Err(error)) => {
                            crate::log!("outline", "{name} documentSymbol failed: {error}");
                            Vec::new()
                        }
                        None => {
                            crate::log!("outline", "{name} did not answer documentSymbol");
                            Vec::new()
                        }
                    };
                    ui.outline_publish(Some(&name), symbols, revision);
                }),
            );
            self.outline.request.set(request);
            return;
        }

        let symbols = context.fallback.map_or_else(Vec::new, |fallback| {
            let buffer = &tab.buffer;
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
            fallback.read(&text)
        });
        self.outline_publish(context.fallback.map(Fallback::source), symbols, revision);
    }

    fn outline_publish(self: &Rc<Self>, source: Option<&str>, symbols: Vec<Symbol>, revision: u64) {
        if let Some(source) = source {
            crate::log_verbose!(
                "outline",
                "From {source}: {} symbol(s)",
                outline::count(&symbols)
            );
        }
        self.outline.revision.set(Some(revision));
        self.sidebar.outline_page.set_symbols(source, symbols);
        self.outline_schedule_follow();
    }

    pub(crate) fn outline_schedule_follow(self: &Rc<Self>) {
        if self.outline.context.borrow().is_none() {
            return;
        }
        if let Some(timer) = self.outline.cursor.borrow_mut().take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(CURSOR_DELAY, move || {
            let Some(ui) = weak.upgrade() else { return };
            ui.outline.cursor.borrow_mut().take();
            let Some(tab) = ui.outline_current_tab() else {
                return;
            };
            if let Some(point) = lsp_position(&tab.buffer, tab.buffer.cursor_position())
                && let Some(name) = ui.sidebar.outline_page.follow(point)
            {
                crate::log_verbose!(
                    "outline",
                    "cursor line {} selected {name:?}",
                    point.line + 1
                );
            }
        });
        *self.outline.cursor.borrow_mut() = Some(timer);
    }

    fn outline_current_tab(&self) -> Option<Rc<Tab>> {
        let (context, tab) = self.outline_context()?;
        let active = self.outline.context.borrow();
        let same_view = active
            .as_ref()
            .is_some_and(|active| active.tab == context.tab && active.path == context.path);
        (same_view && self.outline.revision.get() == Some(tab.revision.get())).then_some(tab)
    }

    pub(crate) fn activate_outline_row(self: &Rc<Self>, index: u32) {
        if let Some(tab) = self.outline_current_tab()
            && let Some(range) = self.sidebar.outline_page.range(index)
        {
            // A rendered page scrolls to the heading instead.
            let page = tab.rendered.borrow().clone();
            if let Some(page) = page {
                page.scroll_to_line(range.start.line + 1);
                page.grab_focus();
                return;
            }
            self.jump_outline(&tab, range);
        }
    }
}

#[cfg(test)]
mod tests;
