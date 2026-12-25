// SPDX-License-Identifier: GPL-3.0-or-later
//! Language-server navigation, rename, workspace edits and formatting.

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use gt_core::lsp::client::ApplyEditRequest;
use gt_core::lsp::workspace_edit::{self, BufferEdit, FileEdit, STALE_EDIT, Target};
use gt_core::navigation::{History, Place};
use lsp_types::{PrepareRenameResponse, TextEdit as ProtocolEdit};
use serde_json::{Value, json};

use super::*;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SAVE_FORMAT_TIMEOUT: Duration = Duration::from_secs(1);

type Reply = Box<dyn FnOnce(&Rc<EditorWindow>, Option<Result<Value, String>>)>;

struct Request {
    client: ClientId,
    timer: glib::SourceId,
    deadline: Instant,
    reply: Reply,
}

#[derive(Clone)]
struct OpenDocument {
    tab: Weak<Tab>,
    client: ClientId,
    uri: String,
    revision: u64,
    epoch: u64,
}

impl OpenDocument {
    fn tab(&self, ui: &EditorWindow) -> Option<Rc<Tab>> {
        let tab = self.view(ui)?;
        (tab.revision.get() == self.revision).then_some(tab)
    }

    fn view(&self, ui: &EditorWindow) -> Option<Rc<Tab>> {
        let tab = self.tab.upgrade()?;
        let lsp = tab.lsp.borrow();
        let valid = ui.index_of(&tab).is_some()
            && tab.loaded.get()
            && !tab.loading.get()
            && lsp.open
            && lsp.epoch == self.epoch
            && lsp.client == Some(self.client)
            && lsp.uri.as_deref() == Some(&self.uri);
        drop(lsp);
        valid.then_some(tab)
    }
}

struct Symbol {
    document: OpenDocument,
    position: Position,
    offset: i32,
    name: String,
}

impl Symbol {
    fn params(&self) -> Value {
        json!({"textDocument": {"uri": self.document.uri}, "position": self.position})
    }

    fn current_tab(&self, ui: &EditorWindow) -> Option<Rc<Tab>> {
        let tab = self.document.tab(ui)?;
        ui.current_tab().filter(|current| Rc::ptr_eq(current, &tab))
    }
}

#[derive(Default)]
pub(super) struct CodeActions {
    pending: RefCell<HashMap<i64, Request>>,
    history: RefCell<History>,
    jump_generation: Cell<u64>,
    symbol_generation: Cell<u64>,
    popover: RefCell<Option<gtk::Popover>>,
    rename: RefCell<Option<Symbol>>,
    definitions: RefCell<Vec<Target>>,
}

impl EditorWindow {
    pub(super) fn install_code_actions(self: &Rc<Self>, tab: &Rc<Tab>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if let Some(ui) = weak.upgrade()
                && weak_tab.upgrade().is_some_and(|tab| tab.view.has_focus())
                && ui.state.rename_accelerator(key, modifiers)
            {
                ui.state
                    .dispatch(Caller::Hotkey, Invocation::new("lsp.rename"));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        tab.view.add_controller(keys);

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        click.connect_pressed(move |gesture, count, x, y| {
            let modifiers = gesture.current_event_state() & gtk::accelerator_get_default_mod_mask();
            if count != 1 || modifiers != gdk::ModifierType::CONTROL_MASK {
                return;
            }
            let (Some(ui), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            let (x, y) =
                tab.view
                    .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            let Some(iter) = tab.view.iter_at_location(x, y) else {
                return;
            };
            if iter.char().is_alphanumeric() || iter.char() == '_' {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                ui.focus_view(TabId::from_raw(tab.id));
                ui.state.dispatch(
                    Caller::Ui,
                    Invocation::new("lsp.goto-definition-at")
                        .arg("offset", i64::from(iter.offset())),
                );
            }
        });
        tab.view.add_controller(click);
    }

    pub(super) fn code_request(
        self: &Rc<Self>,
        client: ClientId,
        method: &str,
        params: Value,
        limit: Duration,
        reply: Reply,
    ) -> Option<i64> {
        let id = self.state.lsp.borrow_mut().request(client, method, params);
        let Some(id) = id else {
            reply(self, None);
            return None;
        };
        let weak = Rc::downgrade(self);
        let deadline = Instant::now() + limit;
        let timer = glib::timeout_add_local_once(limit, move || {
            let Some(ui) = weak.upgrade() else { return };
            let pending = ui.code.pending.borrow_mut().remove(&id);
            if let Some(pending) = pending {
                ui.state.lsp.borrow().cancel_request(client, id);
                (pending.reply)(&ui, None);
            }
        });
        self.code.pending.borrow_mut().insert(
            id,
            Request {
                client,
                deadline,
                timer,
                reply,
            },
        );
        Some(id)
    }

    pub(super) fn cancel_code_request(&self, id: i64) {
        if let Some(request) = self.code.pending.borrow_mut().remove(&id) {
            request.timer.remove();
            self.state.lsp.borrow().cancel_request(request.client, id);
        }
    }

    pub(super) fn code_response(
        self: &Rc<Self>,
        client: ClientId,
        id: i64,
        result: Option<&Value>,
        error: Option<&Value>,
    ) -> bool {
        let mut pending = self.code.pending.borrow_mut();
        if pending
            .get(&id)
            .is_none_or(|request| request.client != client)
        {
            return false;
        }
        let request = pending.remove(&id).expect("matching request");
        drop(pending);
        request.timer.remove();
        let reply = if let Some(error) = error {
            Err(error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned())
        } else {
            Ok(result.cloned().unwrap_or(Value::Null))
        };
        (request.reply)(self, (Instant::now() < request.deadline).then_some(reply));
        true
    }

    fn open_document(&self, tab: &Rc<Tab>) -> Option<(OpenDocument, lsp::ServerFeatures)> {
        let doc = tab.lsp.borrow();
        let client = doc.client?;
        let uri = doc.uri.clone()?;
        if !doc.open
            || !tab.loaded.get()
            || tab.loading.get()
            || self.state.lsp.borrow().state(client) != ClientState::Ready
        {
            return None;
        }
        Some((
            OpenDocument {
                tab: Rc::downgrade(tab),
                client,
                uri,
                revision: tab.revision.get(),
                epoch: doc.epoch,
            },
            self.state.lsp.borrow().features(client),
        ))
    }

    pub(crate) fn request_symbol(self: &Rc<Self>, method: &str, offset: Option<i32>) {
        let generation = self.code.symbol_generation.get().wrapping_add(1);
        self.code.symbol_generation.set(generation);
        self.close_code_popover();
        let Some(tab) = self.current_tab() else {
            return;
        };
        let unavailable = match method {
            "textDocument/definition" => "No definition found",
            "textDocument/references" => "This language server can't find references",
            _ => "This can't be renamed",
        };
        let Some((document, features)) = self.open_document(&tab) else {
            self.toast(unavailable);
            return;
        };
        let supported = match method {
            "textDocument/definition" => features.definition,
            "textDocument/references" => features.references,
            _ => features.rename && !tab.generated.get(),
        };
        if !supported {
            self.toast(unavailable);
            return;
        }
        let offset = offset.unwrap_or_else(|| tab.buffer.cursor_position());
        let iter = tab.buffer.iter_at_offset(offset);
        let name = symbol_name(&tab.buffer, &iter);
        let request_offset =
            if !iter.char().is_alphanumeric() && iter.char() != '_' && !name.is_empty() {
                offset.saturating_sub(1)
            } else {
                offset
            };
        let Some(position) = lsp_position(&tab.buffer, request_offset) else {
            return;
        };
        let symbol = Symbol {
            document,
            position,
            offset,
            name,
        };
        if method == "textDocument/prepareRename" && !features.prepare_rename {
            let name = symbol.name.clone();
            self.show_rename(symbol, &tab, &name);
            return;
        }
        let mut params = symbol.params();
        if method == "textDocument/references" {
            params["context"] = json!({"includeDeclaration": true});
        }
        self.flush_client_documents(symbol.document.client);
        let response_method = method.to_owned();
        let search_revision = self.sidebar.search_revision();
        self.code_request(
            symbol.document.client,
            method,
            params,
            REQUEST_TIMEOUT,
            Box::new(move |ui, reply| {
                if ui.code.symbol_generation.get() != generation {
                    return;
                }
                let Some(tab) = symbol.current_tab(ui) else {
                    return;
                };
                match response_method.as_str() {
                    "textDocument/definition" => {
                        let targets = workspace_edit::locations(
                            reply.as_ref().and_then(|reply| reply.as_ref().ok()),
                        );
                        crate::log!(
                            "navigation",
                            "definition returned {} location(s)",
                            targets.len()
                        );
                        match targets.as_slice() {
                            [] => ui.toast(unavailable),
                            [target] => ui.jump_target(target.clone()),
                            _ => ui.show_definitions(tab, symbol, targets, generation),
                        }
                    }
                    "textDocument/references" => {
                        let targets = workspace_edit::locations(
                            reply.as_ref().and_then(|reply| reply.as_ref().ok()),
                        );
                        if let Some(Err(message)) = reply {
                            ui.toast(if message.is_empty() {
                                unavailable
                            } else {
                                &message
                            });
                            return;
                        }
                        if ui.sidebar.search_revision() == search_revision {
                            ui.show_references(symbol, targets, generation, search_revision);
                        }
                    }
                    _ => {
                        let reply = match reply {
                            Some(Err(message)) if !message.is_empty() => {
                                crate::log!("rename", "prepare refused: {message}");
                                ui.toast(&message);
                                return;
                            }
                            reply => reply,
                        };
                        let prepared = reply.and_then(Result::ok).and_then(|value| {
                            serde_json::from_value::<PrepareRenameResponse>(value).ok()
                        });
                        let name = match prepared {
                            Some(PrepareRenameResponse::RangeWithPlaceholder {
                                placeholder,
                                ..
                            }) => Some(placeholder),
                            Some(PrepareRenameResponse::Range(range)) => {
                                range_text(&tab.buffer, range)
                            }
                            Some(PrepareRenameResponse::DefaultBehavior {
                                default_behavior: true,
                            }) => Some(symbol.name.clone()),
                            _ => None,
                        };
                        if let Some(name) = name {
                            ui.show_rename(symbol, &tab, &name);
                        } else {
                            ui.toast(unavailable);
                        }
                    }
                }
            }),
        );
    }

    fn close_code_popover(&self) {
        self.code.rename.borrow_mut().take();
        self.code.definitions.borrow_mut().clear();
        let old = self.code.popover.borrow_mut().take();
        if let Some(popover) = old {
            popover.popdown();
        }
    }

    fn code_popover(self: &Rc<Self>, tab: &Tab, offset: i32) -> gtk::Popover {
        self.close_code_popover();
        self.hide_hover();
        self.hide_signature();
        let popover = gtk::Popover::new();
        popover.add_css_class("gl-code-popover");
        popover.set_has_arrow(false);
        popover.set_parent(&tab.view);
        let iter = tab.buffer.iter_at_offset(offset);
        let rect = tab.view.iter_location(&iter);
        let (x, y) =
            tab.view
                .buffer_to_window_coords(gtk::TextWindowType::Widget, rect.x(), rect.y());
        popover.set_pointing_to(Some(&gdk::Rectangle::new(
            x,
            y,
            rect.width().max(1),
            rect.height().max(1),
        )));
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |closed| {
            if let Some(ui) = weak.upgrade() {
                let current = ui.code.popover.borrow().as_ref() == Some(closed);
                if current {
                    ui.code.popover.borrow_mut().take();
                    ui.code.rename.borrow_mut().take();
                    ui.code.definitions.borrow_mut().clear();
                }
            }
            closed.unparent();
        });
        *self.code.popover.borrow_mut() = Some(popover.clone());
        popover
    }

    fn show_rename(self: &Rc<Self>, symbol: Symbol, tab: &Tab, name: &str) {
        let popover = self.code_popover(tab, symbol.offset);
        *self.code.rename.borrow_mut() = Some(symbol);
        let entry = gtk::Entry::new();
        entry.add_css_class("gl-code-rename");
        entry.update_property(&[gtk::accessible::Property::Label("New name")]);
        entry.set_text(name);
        let weak = Rc::downgrade(self);
        entry.connect_activate(move |entry| {
            if let Some(ui) = weak.upgrade()
                && !entry.text().trim().is_empty()
            {
                ui.state.dispatch(
                    Caller::Ui,
                    Invocation::new("lsp.rename-to").arg("name", entry.text().to_string()),
                );
            }
        });
        popover.set_child(Some(&entry));
        popover.popup();
        entry.grab_focus();
        entry.select_region(0, -1);
        crate::log!("rename", "prepared {name:?}");
    }

    pub(crate) fn rename_to(self: &Rc<Self>, name: &str) {
        let symbol = self.code.rename.borrow_mut().take();
        self.close_code_popover();
        let Some(symbol) = symbol else { return };
        if symbol.document.tab(self).is_none() {
            self.toast(STALE_EDIT);
            return;
        }
        let mut params = symbol.params();
        params["newName"] = json!(name);
        self.flush_client_documents(symbol.document.client);
        self.code_request(
            symbol.document.client,
            "textDocument/rename",
            params,
            REQUEST_TIMEOUT,
            Box::new(move |ui, reply| {
                if symbol.document.tab(ui).is_none() {
                    ui.workspace_result(Err(STALE_EDIT.to_owned()), None);
                    return;
                }
                match reply {
                    Some(Ok(Value::Null)) => ui.workspace_result(Ok(0), None),
                    Some(Ok(edit)) => ui.start_workspace_edit(
                        &edit,
                        symbol.document.client,
                        None,
                        Some(symbol.document),
                    ),
                    Some(Err(message)) if !message.is_empty() => {
                        ui.workspace_result(Err(message), None)
                    }
                    _ => ui.workspace_result(Err("This can't be renamed".to_owned()), None),
                }
            }),
        );
    }

    /// Non-active tabs can change (for example, a rename undone in a split).
    /// Version the entire server's open view before asking about the workspace.
    fn flush_client_documents(&self, client: ClientId) {
        for window in self.state.window_list() {
            for doc in window.unique_documents() {
                let attached = doc.lsp_client() == Some(client) && doc.lsp_open();
                if attached {
                    window.flush_lsp_changes(&doc);
                }
            }
        }
    }

    pub(crate) fn uses_client(&self, client: ClientId) -> bool {
        self.tabs.borrow().iter().any(|tab| {
            let lsp = tab.lsp.borrow();
            lsp.open && lsp.client == Some(client)
        })
    }

    pub(crate) fn apply_server_edit(self: &Rc<Self>, request: ApplyEditRequest) {
        let edit = request.params.get("edit").cloned().unwrap_or(Value::Null);
        self.start_workspace_edit(&edit, request.client, Some(request), None);
    }

    fn start_workspace_edit(
        self: &Rc<Self>,
        edit: &Value,
        client: ClientId,
        request: Option<ApplyEditRequest>,
        origin: Option<OpenDocument>,
    ) {
        let staged = self.stage_workspace_edit(edit, client);
        let staged = match staged {
            Ok(staged) => staged,
            Err(error) => {
                self.workspace_result(Err(error), request);
                return;
            }
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let loaded = wait_for_tabs(staged.iter().map(|target| &target.tab)).await;
            let Some(ui) = weak.upgrade() else {
                if let Some(request) = request {
                    request.respond(Err("The editor window closed"));
                }
                return;
            };
            let outcome = if !loaded {
                Err("A file could not be opened for the language-server edit".to_owned())
            } else if origin.is_some_and(|origin| origin.tab(&ui).is_none())
                || request
                    .as_ref()
                    .is_some_and(|request| !request.server_connected())
                || ui.state.lsp.borrow().state(client) != ClientState::Ready
            {
                Err(STALE_EDIT.to_owned())
            } else {
                commit_workspace_edit(&staged, client)
            };
            if outcome.is_err() {
                for target in &staged {
                    if let (Some(ui), Some(tab)) = (target.window.upgrade(), target.tab.upgrade())
                        && !tab.loaded.get()
                        && !tab.loading.get()
                    {
                        ui.discard_failed_replace_tab(&tab, target.created);
                    }
                }
            }
            ui.workspace_result(outcome, request);
        });
    }

    fn stage_workspace_edit(
        self: &Rc<Self>,
        edit: &Value,
        client: ClientId,
    ) -> Result<Vec<StagedEdit>, String> {
        let files = workspace_edit::parse_workspace_edit(edit)?;
        let windows = self.state.window_list();
        let mut plan = Vec::new();
        let mut identities = HashSet::new();
        // No tabs open until every existing target passes the version and path checks.
        for (path, edit) in files {
            let identity = std::fs::canonicalize(&path)
                .map_err(|_| format!("Could not open {} for editing", path.display()))?;
            if !identity.is_file() || paths::is_generated(&path) || paths::is_generated(&identity) {
                return Err(format!("This file cannot be edited: {}", path.display()));
            }
            if !identities.insert(identity.clone()) {
                return Err("The language server addressed the same file more than once".to_owned());
            }
            let mut owners = windows.iter().flat_map(|ui| {
                ui.find_workspace_tabs(&path, &identity)
                    .into_iter()
                    .map(move |tab| (ui, tab))
            });
            let owner = owners.next();
            if owners.next().is_some() {
                return Err(format!("{} has more than one open buffer", path.display()));
            }
            if let Some((_, tab)) = &owner {
                check_tab_version(tab, edit.version, client)?;
            }
            plan.push((path, identity, edit, owner));
        }
        let mut staged = Vec::new();
        for (path, identity, edit, owner) in plan {
            let (ui, tab, created) = if let Some((ui, tab)) = owner {
                (ui, tab, false)
            } else {
                let (tab, created) = self
                    .open_tab_in(&path, None, None, true)
                    .ok_or("Could not open a file for editing")?;
                (self, tab, created)
            };
            let revision = (!tab.loading.get()).then(|| tab.revision.get());
            staged.push(StagedEdit {
                window: Rc::downgrade(ui),
                tab: Rc::downgrade(&tab),
                path,
                identity,
                edit,
                revision,
                created,
            });
        }
        Ok(staged)
    }

    fn find_workspace_tabs(&self, path: &Path, identity: &Path) -> Vec<Rc<Tab>> {
        let mut documents = HashSet::new();
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| {
                let candidate = tab.loading_path.borrow();
                let saved = tab.path.borrow();
                candidate
                    .as_deref()
                    .or(saved.as_deref())
                    .is_some_and(|candidate| {
                        (candidate == path
                            || std::fs::canonicalize(candidate)
                                .is_ok_and(|candidate| candidate == identity))
                            && documents.insert(Rc::as_ptr(&tab.doc))
                    })
            })
            .cloned()
            .collect()
    }

    fn workspace_result(&self, result: Result<usize, String>, request: Option<ApplyEditRequest>) {
        match &result {
            Ok(count) if request.is_none() => self.toast(&format!(
                "Renamed in {count} files. Review the tabs, then Save All."
            )),
            Ok(count) => self.toast(&format!(
                "Edited {count} files. Review the tabs, then Save All."
            )),
            Err(error) => self.toast(error),
        }
        let source = if request.is_some() {
            "workspace/applyEdit"
        } else {
            "rename"
        };
        match &result {
            Ok(count) => crate::log!("workspace-edit", "{source} applied in {count} file(s)"),
            Err(error) => crate::log!("workspace-edit", "{source} refused: {error}"),
        }
        if let Some(request) = request {
            request.respond(result.as_ref().map(|_| ()).map_err(String::as_str));
        }
    }

    pub(crate) fn format_document(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else {
            return;
        };
        let Some((document, features)) = self.open_document(&tab).filter(|_| format_allowed(&tab))
        else {
            let doc = tab.lsp.borrow();
            crate::log!(
                "format",
                "not sent for {}: client {:?}, open {}, loaded {}, loading {}, allowed {}",
                tab.name.borrow(),
                doc.client
                    .map(|client| self.state.lsp.borrow().state(client)),
                doc.open,
                tab.loaded.get(),
                tab.loading.get(),
                format_allowed(&tab)
            );
            drop(doc);
            self.toast("This language server can't format");
            return;
        };
        let range = tab.buffer.selection_bounds().and_then(|(start, end)| {
            Some(Range::new(
                lsp_position(&tab.buffer, start.offset())?,
                lsp_position(&tab.buffer, end.offset())?,
            ))
        });
        let range = range.filter(|_| features.range_formatting);
        if range.is_none() && !features.formatting {
            crate::log!(
                "format",
                "not sent for {}: the server offers no formatting ({features:?})",
                tab.name.borrow()
            );
            self.toast("This language server can't format");
            return;
        }
        // M4e: formatting rewrites whole regions, so it works on one cursor.
        tab.view.collapse_cursors();
        let (method, params) = format_request(&tab, &document, range);
        self.flush_lsp_changes(&tab.doc);
        self.code_request(
            document.client,
            method,
            params,
            REQUEST_TIMEOUT,
            Box::new(move |ui, reply| {
                let Some(tab) = document.tab(ui).filter(|tab| format_allowed(tab)) else {
                    return;
                };
                match format_reply(&tab, reply) {
                    Ok(count) => crate::log!(
                        "format",
                        "{method} applied {count} edit(s) to {}",
                        tab.name.borrow()
                    ),
                    Err(error) => ui.toast(&error),
                }
            }),
        );
    }

    pub(super) fn format_before_save(self: &Rc<Self>, tab: &Rc<Tab>, save: SaveDone) {
        let eligible = self.state.config().format_on_save && format_allowed(tab);
        let Some((document, _)) = self
            .open_document(tab)
            .filter(|(_, features)| eligible && features.formatting)
        else {
            save(self, tab);
            return;
        };
        tab.view.collapse_cursors();
        let (method, params) = format_request(tab, &document, None);
        self.flush_lsp_changes(&tab.doc);
        let weak = Rc::downgrade(tab);
        let file = tab.path.borrow().clone();
        self.code_request(
            document.client,
            method,
            params,
            SAVE_FORMAT_TIMEOUT,
            Box::new(move |ui, reply| {
                let Some(tab) = weak
                    .upgrade()
                    .filter(|tab| ui.index_of(tab).is_some() && *tab.path.borrow() == file)
                else {
                    return;
                };
                if reply.is_none() {
                    crate::log!(
                        "format",
                        "format on save timed out after 1 s for {}; saving",
                        tab.name.borrow()
                    );
                } else if document.tab(ui).is_some() && format_allowed(&tab) {
                    match format_reply(&tab, reply) {
                        Ok(count) => crate::log!(
                            "format",
                            "format on save applied {count} edit(s) to {}",
                            tab.name.borrow()
                        ),
                        Err(error) => {
                            crate::log!("format", "{}: {error}; saving", tab.name.borrow())
                        }
                    }
                } else {
                    crate::log!(
                        "format",
                        "{} changed during format on save; saving current text",
                        tab.name.borrow()
                    );
                }
                save(ui, &tab);
            }),
        );
    }

    pub(crate) fn jump_search_match(self: &Rc<Self>, path: &Path, line: u32, start: u32, end: u32) {
        let point = (line.saturating_sub(1), start);
        self.jump(path, Jump::Place(point, (point.0, end)), true);
    }

    pub(super) fn jump_outline(&self, tab: &Tab, range: Range) {
        let path = tab.path.borrow().clone();
        let Some(path) = path else {
            return;
        };
        let generation = self.code.jump_generation.get().wrapping_add(1);
        self.code.jump_generation.set(generation);
        let origin = current_place(tab);
        self.finish_jump(tab, &path, Jump::Protocol(range), origin, true);
        tab.view.grab_focus();
    }

    pub(crate) fn jump_target(self: &Rc<Self>, target: Target) {
        self.jump(&target.path, Jump::Protocol(target.range), true);
    }

    pub(crate) fn navigate(self: &Rc<Self>, forward: bool) {
        let place = self.code.history.borrow_mut().step(forward).cloned();
        if let Some(place) = place {
            crate::log!(
                "navigation",
                "history {} -> {}:{}",
                if forward { "forward" } else { "back" },
                place.path.display(),
                place.start.0 + 1
            );
            self.jump(&place.path, Jump::Place(place.start, place.end), false);
        }
    }

    fn jump(self: &Rc<Self>, path: &Path, target: Jump, record: bool) {
        let generation = self.code.jump_generation.get().wrapping_add(1);
        self.code.jump_generation.set(generation);
        let origin = self.current_tab().and_then(|tab| current_place(&tab));
        let Some((tab, _)) = self.open_tab_at(path, None, None) else {
            return;
        };
        if !tab.loading.get() {
            self.finish_jump(&tab, path, target, origin, record);
            return;
        }
        let weak = Rc::downgrade(self);
        let tab = Rc::downgrade(&tab);
        let path = path.to_path_buf();
        glib::spawn_future_local(async move {
            wait_for_tabs([&tab]).await;
            if let (Some(ui), Some(tab)) = (weak.upgrade(), tab.upgrade())
                && ui.code.jump_generation.get() == generation
                && ui
                    .current_tab()
                    .is_some_and(|current| Rc::ptr_eq(&tab, &current))
            {
                ui.finish_jump(&tab, &path, target, origin, record);
            }
        });
    }

    fn finish_jump(
        &self,
        tab: &Tab,
        path: &Path,
        target: Jump,
        origin: Option<Place>,
        record: bool,
    ) {
        if !tab.loaded.get() || tab.path.borrow().as_deref() != Some(path) {
            return;
        }
        self.show_source(tab);
        let (start, end) = match target {
            Jump::Protocol(range) => (
                navigation_offset(&tab.buffer, range.start),
                navigation_offset(&tab.buffer, range.end),
            ),
            Jump::Place(start, end) => (
                place_offset(&tab.buffer, start),
                place_offset(&tab.buffer, end),
            ),
        };
        let mut start = tab.buffer.iter_at_offset(start);
        let end = tab.buffer.iter_at_offset(end);
        tab.buffer.select_range(&start, &end);
        tab.saved_cursor.set(start.offset());
        *tab.saved_selection.borrow_mut() = tab
            .buffer
            .selection_bounds()
            .map(|(start, end)| (start.offset(), end.offset()));
        tab.view.scroll_to_iter(&mut start, 0.2, true, 0.0, 0.3);
        scroll_to_cursor_when_mapped(tab.view.upcast_ref(), &tab.buffer);
        let line = start.line() + 1;
        if record && let Some(place) = current_place(tab) {
            self.code.history.borrow_mut().record(origin, place);
        }
        crate::log!(
            "navigation",
            "jumped to {}:{line} chars {}..{}",
            path.display(),
            start.offset(),
            end.offset()
        );
    }

    fn show_definitions(
        self: &Rc<Self>,
        tab: Rc<Tab>,
        symbol: Symbol,
        targets: Vec<Target>,
        generation: u64,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let previews = target_previews(&weak, &targets).await;
            let Some(ui) = weak.upgrade() else { return };
            if ui.code.symbol_generation.get() != generation || symbol.current_tab(&ui).is_none() {
                return;
            }
            let popover = ui.code_popover(&tab, symbol.offset);
            let list = gtk::ListBox::new();
            list.add_css_class("gl-definition-list");
            list.set_activate_on_single_click(true);
            for (target, matched) in targets.iter().zip(previews) {
                let trimmed = search::shown_line(&matched.text, matched.start, matched.end).text;
                let path = ui.relative_location(&target.path);
                let row = gtk::ListBoxRow::new();
                let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
                body.add_css_class("gl-definition-row");
                for text in [format!("{path}:{}", matched.line), trimmed] {
                    let label = gtk::Label::new(Some(&text));
                    label.set_xalign(0.0);
                    label.set_ellipsize(pango::EllipsizeMode::End);
                    label.set_max_width_chars(64);
                    body.append(&label);
                }
                row.set_child(Some(&body));
                list.append(&row);
            }
            let weak = Rc::downgrade(&ui);
            list.connect_row_activated(move |_, row| {
                if let Some(ui) = weak.upgrade() {
                    ui.state.dispatch(
                        Caller::Ui,
                        Invocation::new("lsp.choose-definition")
                            .arg("index", i64::from(row.index())),
                    );
                }
            });
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroller.set_propagate_natural_height(true);
            scroller.set_propagate_natural_width(true);
            scroller.set_max_content_height(scaled(
                f64::from(crate::look::tokens::DEFAULT_H) / 3.0,
                ui.state.scale(),
            ));
            scroller.set_child(Some(&list));
            popover.set_child(Some(&scroller));
            *ui.code.definitions.borrow_mut() = targets;
            popover.popup();
            if let Some(row) = list.row_at_index(0) {
                list.select_row(Some(&row));
                row.grab_focus();
            }
        });
    }

    pub(crate) fn choose_definition(self: &Rc<Self>, index: usize) {
        let target = self.code.definitions.borrow().get(index).cloned();
        if let Some(target) = target {
            self.close_code_popover();
            self.jump_target(target);
        }
    }

    fn show_references(
        self: &Rc<Self>,
        symbol: Symbol,
        targets: Vec<Target>,
        generation: u64,
        search_revision: u64,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let previews = target_previews(&weak, &targets).await;
            let Some(ui) = weak.upgrade() else { return };
            if ui.code.symbol_generation.get() != generation
                || symbol.current_tab(&ui).is_none()
                || ui.sidebar.search_revision() != search_revision
            {
                return;
            }
            let mut groups = BTreeMap::new();
            let count = targets.len();
            for (target, matched) in targets.into_iter().zip(previews) {
                groups
                    .entry(target.path.clone())
                    .or_insert_with(Vec::new)
                    .push((target, matched));
            }
            let files = groups.into_iter().map(|(path, hits)| {
                let relative = ui.relative_location(&path);
                (path, relative, hits)
            });
            if ui.sidebar_collapsed.get() {
                ui.toggle_sidebar(true);
            }
            let name = if symbol.name.is_empty() {
                "symbol"
            } else {
                &symbol.name
            };
            ui.sidebar
                .show_references(&format!("References to {name} ({count})"), files);
            crate::log!("references", "{name}: {count} reference(s)");
        });
    }

    fn relative_location(&self, path: &Path) -> String {
        let root = self.project_root().or_else(|| {
            self.current_path()
                .and_then(|path| path.parent().map(Path::to_path_buf))
        });
        root.as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    pub(crate) fn clear_references(self: &Rc<Self>) {
        self.sidebar.back_to_search();
    }
}

#[derive(Clone, Copy)]
enum Jump {
    Protocol(Range),
    Place((u32, u32), (u32, u32)),
}

fn text(buffer: &sourceview5::Buffer) -> String {
    buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), true)
        .to_string()
}

fn symbol_name(buffer: &sourceview5::Buffer, iter: &gtk::TextIter) -> String {
    let name_char = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut start = *iter;
    let mut end = *iter;
    loop {
        let mut previous = start;
        if !previous.backward_char() || !name_char(previous.char()) {
            break;
        }
        start = previous;
    }
    while name_char(end.char()) {
        if !end.forward_char() {
            break;
        }
    }
    buffer.text(&start, &end, true).to_string()
}

fn range_text(buffer: &sourceview5::Buffer, range: Range) -> Option<String> {
    let start = offset_for(buffer, range.start)?;
    let end = offset_for(buffer, range.end)?;
    (start <= end).then(|| {
        buffer
            .text(
                &buffer.iter_at_offset(start),
                &buffer.iter_at_offset(end),
                true,
            )
            .to_string()
    })
}

fn current_place(tab: &Tab) -> Option<Place> {
    let path = tab.path.borrow().clone()?;
    let (start, end) = tab.buffer.selection_bounds().unwrap_or_else(|| {
        let cursor = tab.buffer.iter_at_offset(tab.buffer.cursor_position());
        (cursor, cursor)
    });
    let point = |iter: gtk::TextIter| (iter.line() as u32, iter.line_offset() as u32);
    Some(Place {
        path,
        start: point(start),
        end: point(end),
    })
}

fn line_ending(buffer: &sourceview5::Buffer, line: u32) -> (gtk::TextIter, gtk::TextIter) {
    let start = buffer
        .iter_at_line(line.min(buffer.line_count().saturating_sub(1) as u32) as i32)
        .unwrap_or_else(|| buffer.end_iter());
    let mut end = start;
    if !end.ends_line() {
        end.forward_to_line_end();
    }
    (start, end)
}

fn navigation_offset(buffer: &sourceview5::Buffer, position: Position) -> i32 {
    let (start, end) = line_ending(buffer, position.line);
    let line = buffer.text(&start, &end, true);
    start.offset() + lsp::position::utf16_to_char(&line, position.character) as i32
}

fn place_offset(buffer: &sourceview5::Buffer, (line, column): (u32, u32)) -> i32 {
    let (start, end) = line_ending(buffer, line);
    start.offset() + column.min((end.offset() - start.offset()) as u32) as i32
}

async fn wait_for_tabs<'a>(tabs: impl IntoIterator<Item = &'a Weak<Tab>>) -> bool {
    let tabs: Vec<_> = tabs.into_iter().collect();
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    loop {
        let mut loading = false;
        for tab in &tabs {
            let Some(tab) = tab.upgrade() else {
                return false;
            };
            if tab.loading.get() {
                loading = true;
            } else if !tab.loaded.get() {
                return false;
            }
        }
        if !loading {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        glib::timeout_future(Duration::from_millis(15)).await;
    }
}

async fn target_previews(ui: &Weak<EditorWindow>, targets: &[Target]) -> Vec<search::Match> {
    let mut buffers = HashMap::new();
    let mut previews = Vec::with_capacity(targets.len());
    for target in targets {
        if !buffers.contains_key(&target.path) {
            let mut buffer = ui.upgrade().and_then(|ui| {
                ui.existing_view_for(&target.path)
                    .and_then(|index| ui.tabs.borrow().get(index).cloned())
                    .filter(|tab| tab.loaded.get() && !tab.loading.get())
                    .map(|tab| tab.buffer())
            });
            if buffer.is_none() {
                let preview = sourceview5::Buffer::new(None);
                let file = sourceview5::File::new();
                file.set_location(Some(&gio::File::for_path(&target.path)));
                let loader = sourceview5::FileLoader::new(&preview, &file);
                let (load, _) = loader.load_future(glib::Priority::DEFAULT);
                if load.await.is_ok() {
                    buffer = Some(preview);
                }
            }
            buffers.insert(target.path.clone(), buffer);
        }
        let line = target.range.start.line;
        let mut matched = search::Match {
            line: line.saturating_add(1),
            text: String::new(),
            start: target.range.start.character,
            end: target.range.end.character,
        };
        if let Some(buffer) = &buffers[&target.path] {
            let (start, end) = line_ending(buffer, line);
            matched.text = buffer.text(&start, &end, true).to_string();
            matched.start =
                lsp::position::utf16_to_char(&matched.text, target.range.start.character) as u32;
            matched.end = if target.range.end.line == line {
                lsp::position::utf16_to_char(&matched.text, target.range.end.character) as u32
            } else {
                matched.text.chars().count() as u32
            };
        }
        previews.push(matched);
    }
    previews
}

struct StagedEdit {
    window: Weak<EditorWindow>,
    tab: Weak<Tab>,
    path: PathBuf,
    identity: PathBuf,
    edit: FileEdit,
    revision: Option<u64>,
    created: bool,
}

fn check_tab_version(
    tab: &Tab,
    expected: Option<i32>,
    client: ClientId,
) -> Result<(), &'static str> {
    let doc = tab.lsp.borrow();
    let version = (doc.open && doc.client == Some(client)).then_some(doc.version);
    workspace_edit::check_version(expected, Some((version, !doc.pending.is_empty())))
}

fn commit_workspace_edit(staged: &[StagedEdit], client: ClientId) -> Result<usize, String> {
    let mut ready = Vec::new();
    for target in staged {
        let ui = target.window.upgrade().ok_or(STALE_EDIT)?;
        let tab = target.tab.upgrade().ok_or(STALE_EDIT)?;
        let same_path = tab.path.borrow().as_deref().is_some_and(|path| {
            std::fs::canonicalize(path).is_ok_and(|path| path == target.identity)
        });
        let revision = target.revision.unwrap_or_else(|| tab.loaded_revision.get());
        if ui.index_of(&tab).is_none()
            || !format_allowed(&tab)
            || !same_path
            || tab.revision.get() != revision
        {
            return Err(STALE_EDIT.to_owned());
        }
        if !target.created {
            check_tab_version(&tab, target.edit.version, client)?;
        }
        let snapshot = text(&tab.buffer);
        let edits = workspace_edit::buffer_edits(&snapshot, &target.edit.edits)
            .map_err(|error| format!("{error}: {}", target.path.display()))?;
        if !edits.is_empty() {
            ready.push((ui, tab, edits));
        }
    }
    let count = ready.len();
    for (ui, tab, edits) in ready {
        apply_buffer_edits(&tab.buffer, &edits);
        // M4e: rename and code actions keep the extra cursors; the marks
        // moved with the edits, so cursors that met merge.
        tab.view.after_external_edit();
        ui.flush_lsp_changes(&tab.doc);
        crate::log!(
            "workspace-edit",
            "{}: {} edit(s), modified {}",
            tab.name.borrow(),
            edits.len(),
            tab.buffer.is_modified()
        );
    }
    Ok(count)
}

fn format_allowed(tab: &Tab) -> bool {
    tab.loaded.get()
        && !tab.loading.get()
        && !tab.generated.get()
        && !tab
            .path
            .borrow()
            .as_deref()
            .is_some_and(paths::is_generated)
}

fn format_request(
    tab: &Tab,
    document: &OpenDocument,
    range: Option<Range>,
) -> (&'static str, Value) {
    let mut params = json!({"textDocument": {"uri": document.uri}, "options": {
        "tabSize": tab.view.tab_width(), "insertSpaces": tab.view.is_insert_spaces_instead_of_tabs(),
    }});
    let method = if let Some(range) = range {
        params["range"] = json!(range);
        "textDocument/rangeFormatting"
    } else {
        "textDocument/formatting"
    };
    (method, params)
}

fn format_reply(tab: &Tab, reply: Option<Result<Value, String>>) -> Result<usize, String> {
    let value = reply.ok_or("Formatting timed out")??;
    if value.is_null() {
        return Ok(0);
    }
    let reply: Vec<ProtocolEdit> =
        serde_json::from_value(value).map_err(|_| "Invalid formatting edits")?;
    let before = text(&tab.buffer);
    let mut edits = workspace_edit::buffer_edits(&before, &reply)?;
    // The loader strips the final newline from the buffer when its saver is
    // configured to supply it. Rustfmt can add that newline to its LSP text.
    if tab.buffer.is_implicit_trailing_newline()
        && let Some(edit) = edits.first_mut()
        && edit.end == tab.buffer.char_count()
        && edit.text.ends_with('\n')
    {
        edit.text.pop();
        if edit.start == edit.end && edit.text.is_empty() {
            edits.remove(0);
        }
    }
    if edits.is_empty() {
        return Ok(0);
    }
    // Cursors added while the request was out go too (M4e).
    tab.view.collapse_cursors();
    let map = |offset| workspace_edit::formatted_offset(&before, &edits, offset);
    let cursor = map(tab.buffer.cursor_position());
    let bound = map(tab
        .buffer
        .iter_at_mark(&tab.buffer.selection_bound())
        .offset());
    let saved_cursor = map(tab.saved_cursor.get());
    let saved_selection = tab
        .saved_selection
        .borrow()
        .map(|(start, end)| (map(start), map(end)));
    let rect = tab.view.visible_rect();
    let anchor = tab
        .view
        .iter_at_location(rect.x(), rect.y())
        .unwrap_or_else(|| tab.view.line_at_y(rect.y()).0);
    let anchor = (map(anchor.offset()), tab.view.iter_location(&anchor));
    apply_buffer_edits(&tab.buffer, &edits);
    tab.buffer.select_range(
        &tab.buffer.iter_at_offset(cursor),
        &tab.buffer.iter_at_offset(bound),
    );
    tab.saved_cursor.set(saved_cursor);
    *tab.saved_selection.borrow_mut() = saved_selection;
    if tab.view.is_mapped() {
        let (offset, old) = anchor;
        let anchor = tab
            .buffer
            .create_mark(None, &tab.buffer.iter_at_offset(offset), true);
        let buffer = tab.buffer.clone();
        let horizontal = tab.scroller.hadjustment();
        let vertical = tab.scroller.vadjustment();
        tab.view.add_tick_callback(move |view, _| {
            let location = view.iter_location(&buffer.iter_at_mark(&anchor));
            buffer.delete_mark(&anchor);
            horizontal.set_value(f64::from(location.x() + rect.x() - old.x()));
            vertical.set_value(f64::from(location.y() + rect.y() - old.y()));
            glib::ControlFlow::Break
        });
    }
    Ok(edits.len())
}

fn apply_buffer_edits(buffer: &sourceview5::Buffer, edits: &[BufferEdit]) {
    buffer.begin_user_action();
    for edit in edits {
        let mut start = buffer.iter_at_offset(edit.start);
        let mut end = buffer.iter_at_offset(edit.end);
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &edit.text);
    }
    buffer.end_user_action();
}

#[cfg(test)]
mod tests;
