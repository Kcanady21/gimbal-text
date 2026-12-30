// SPDX-License-Identifier: GPL-3.0-or-later
//! One language server's process, its reader and writer threads, and the
//! manager the UI talks to.
//!
//! The UI thread never blocks: it hands messages to a supervisor over a
//! `std::sync::mpsc` channel and receives [`ServerEvent`]s over the same
//! `async-channel` the rest of the app uses. The supervisor owns the child,
//! the crash count and the 2 s shutdown grace, so the GTK loop is never
//! waiting on a process.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver as ControlReceiver, Sender as ControlSender};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use lsp_types::{
    Diagnostic, InitializeResult, PublishDiagnosticsParams, ServerCapabilities,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncSaveOptions,
};
use serde_json::{Value, json};

use super::features::ServerFeatures;
use super::frame;
use super::sync::TextEdit;
use super::{file_uri, server_name};

pub type ClientId = u64;

const INITIALIZE_ID: i64 = 1;
const SHUTDOWN_ID: i64 = 2;
/// The client's own ids end at 2; every UI request starts here, so a response
/// can be told apart from initialize and shutdown without a table.
const FIRST_REQUEST_ID: i64 = 3;
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// One server's identity: a language and the folder it roots at.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ServerKey {
    pub language: String,
    pub root: PathBuf,
}

/// What to start. The manager keeps the key and command; the UI only builds
/// this from the server table and the config.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerSpec {
    pub key: ServerKey,
    pub command: Vec<String>,
    pub settings: Option<Value>,
    pub startup_note: Option<String>,
}

impl ServerSpec {
    pub fn name(&self) -> String {
        server_name(&self.command)
    }
}

/// How much of a document the server asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncKind {
    None,
    Full,
    Incremental,
}

/// The lifecycle state shown in the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientState {
    Starting,
    Ready,
    Stopped,
    Crashed,
    Failed,
}

impl ClientState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Stopped => "stopped",
            Self::Crashed => "crashed",
            Self::Failed => "failed",
        }
    }
}

/// The restart delays and the crash window. Tests use a short copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    pub delays: [Duration; 3],
    pub window: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            delays: [
                Duration::from_secs(1),
                Duration::from_secs(3),
                Duration::from_secs(10),
            ],
            window: Duration::from_secs(300),
        }
    }
}

/// Everything the UI needs to hear from a server.
#[derive(Clone, Debug)]
pub enum ServerEvent {
    Started {
        client: ClientId,
        key: ServerKey,
        name: String,
        command: String,
        startup_note: Option<String>,
    },
    Ready {
        client: ClientId,
        key: ServerKey,
        name: String,
        sync: SyncKind,
        save_include_text: bool,
        features: ServerFeatures,
    },
    Diagnostics {
        client: ClientId,
        key: ServerKey,
        name: String,
        uri: String,
        version: Option<i32>,
        diagnostics: Vec<Diagnostic>,
    },
    Stopped {
        client: ClientId,
        key: ServerKey,
        name: String,
    },
    Crashed {
        client: ClientId,
        key: ServerKey,
        name: String,
        restart_in_ms: Option<u64>,
        gave_up: bool,
    },
    Failed {
        client: ClientId,
        key: ServerKey,
        name: String,
        message: String,
    },
    Traffic {
        client: ClientId,
        name: String,
        outgoing: bool,
        summary: String,
    },
    Stderr {
        client: ClientId,
        name: String,
        line: String,
    },
    LogMessage {
        client: ClientId,
        name: String,
        message: String,
    },
    ApplyEdit(ApplyEditRequest),
    /// A response to a request the UI sent. `result` is `None` on error.
    Response {
        client: ClientId,
        id: i64,
        result: Option<Value>,
        error: Option<Value>,
    },
}

/// Reply on the originating process's channel, even if that process restarts.
#[derive(Clone, Debug)]
pub struct ApplyEditRequest {
    pub client: ClientId,
    pub params: Value,
    id: Value,
    outgoing: Sender<Vec<u8>>,
}

impl ApplyEditRequest {
    pub fn server_connected(&self) -> bool {
        !self.outgoing.is_closed()
    }

    pub fn respond(self, outcome: Result<(), &str>) {
        let result = match outcome {
            Ok(()) => json!({"applied": true}),
            Err(message) => json!({"applied": false, "failureReason": message}),
        };
        let reply = json!({"jsonrpc": "2.0", "id": self.id, "result": result});
        let _ = self.outgoing.try_send(frame::encode(&reply.to_string()));
    }
}

enum Control {
    Send(Vec<u8>),
    Stop,
}

struct Handle {
    id: ClientId,
    control: ControlSender<Control>,
}

/// Every running server, keyed by language and root. One manager belongs to
/// the application; a window only asks it for a client id.
pub struct LspManager {
    clients: HashMap<ServerKey, Handle>,
    states: HashMap<ClientId, ClientState>,
    names: HashMap<ClientId, String>,
    keys: HashMap<ClientId, ServerKey>,
    sync: HashMap<ClientId, (SyncKind, bool)>,
    features: HashMap<ClientId, ServerFeatures>,
    /// Per client: URI → how many windows have the document open in its
    /// process. A process that ends takes them along.
    open: HashMap<ClientId, HashMap<String, usize>>,
    events: Sender<ServerEvent>,
    receiver: Receiver<ServerEvent>,
    next_id: ClientId,
    next_request_id: i64,
    backoff: Backoff,
}

impl Default for LspManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LspManager {
    pub fn new() -> Self {
        Self::with_backoff(Backoff::default())
    }

    pub fn with_backoff(backoff: Backoff) -> Self {
        let (events, receiver) = async_channel::unbounded();
        Self {
            clients: HashMap::new(),
            states: HashMap::new(),
            names: HashMap::new(),
            keys: HashMap::new(),
            sync: HashMap::new(),
            features: HashMap::new(),
            open: HashMap::new(),
            events,
            receiver,
            next_id: 1,
            next_request_id: FIRST_REQUEST_ID,
            backoff,
        }
    }

    pub fn receiver(&self) -> Receiver<ServerEvent> {
        self.receiver.clone()
    }

    /// Start `spec` unless its key already has a client. The new client is
    /// `Starting`; the caller waits for its `Ready` before sending `didOpen`.
    pub fn ensure(&mut self, spec: ServerSpec) -> ClientId {
        if let Some(handle) = self.clients.get(&spec.key) {
            let state = self
                .states
                .get(&handle.id)
                .copied()
                .unwrap_or(ClientState::Stopped);
            if !matches!(state, ClientState::Stopped | ClientState::Failed) {
                return handle.id;
            }
            // A stopped or failed client cannot serve the document again;
            // dropping its control sender ends the supervisor.
            self.clients.remove(&spec.key);
        }
        let id = self.next_id;
        self.next_id += 1;
        let name = spec.name();
        let key = spec.key.clone();
        self.states.insert(id, ClientState::Starting);
        self.names.insert(id, name.clone());
        self.keys.insert(id, key.clone());
        let (control, control_rx) = mpsc::channel();
        self.clients.insert(key.clone(), Handle { id, control });
        let events = self.events.clone();
        let backoff = self.backoff;
        let thread_key = key.clone();
        let thread_name = name.clone();
        let spawned = thread::Builder::new()
            .name(format!("gt-lsp-{id}"))
            .spawn(move || {
                supervise(
                    id,
                    thread_key,
                    thread_name,
                    spec,
                    events,
                    control_rx,
                    backoff,
                )
            });
        if let Err(error) = spawned {
            self.states.insert(id, ClientState::Failed);
            let _ = self.events.try_send(ServerEvent::Failed {
                client: id,
                key,
                name,
                message: format!("cannot start the server thread: {error}"),
            });
        }
        id
    }

    pub fn note_event(&mut self, event: &ServerEvent) {
        // Told to stop while it was starting, it is over, whatever it says.
        if let ServerEvent::Started { client, .. } | ServerEvent::Ready { client, .. } = event
            && self.states.get(client) == Some(&ClientState::Stopped)
        {
            return;
        }
        match event {
            ServerEvent::Started { client, .. } => {
                self.states.insert(*client, ClientState::Starting);
            }
            ServerEvent::Ready {
                client,
                sync,
                save_include_text,
                features,
                ..
            } => {
                self.states.insert(*client, ClientState::Ready);
                self.sync.insert(*client, (*sync, *save_include_text));
                self.features.insert(*client, features.clone());
            }
            ServerEvent::Stopped { client, .. } => {
                self.states.insert(*client, ClientState::Stopped);
                self.forget(*client);
            }
            ServerEvent::Crashed {
                client, gave_up, ..
            } => {
                self.states.insert(*client, ClientState::Crashed);
                // A replacement process has seen no documents yet; the
                // windows open them again on Ready.
                self.open.remove(client);
                if *gave_up {
                    // The supervisor has given up; a later ensure starts a
                    // fresh process, as `lsp.restart` does.
                    self.forget(*client);
                }
            }
            ServerEvent::Failed { client, .. } => {
                self.states.insert(*client, ClientState::Failed);
                self.forget(*client);
            }
            _ => {}
        }
    }

    /// `client` is over for good; its id is never used again. Only how it
    /// ended is worth keeping.
    fn forget(&mut self, client: ClientId) {
        self.clients.retain(|_, handle| handle.id != client);
        self.names.remove(&client);
        self.keys.remove(&client);
        self.sync.remove(&client);
        self.features.remove(&client);
        self.open.remove(&client);
    }

    pub fn state(&self, client: ClientId) -> ClientState {
        self.states
            .get(&client)
            .copied()
            .unwrap_or(ClientState::Stopped)
    }

    /// The sync kind and save-include-text a ready server negotiated.
    pub fn negotiated(&self, client: ClientId) -> Option<(SyncKind, bool)> {
        self.sync.get(&client).copied()
    }

    pub fn name(&self, client: ClientId) -> Option<&str> {
        self.names.get(&client).map(String::as_str)
    }

    /// What the server advertised at `Ready`; empty before that.
    pub fn features(&self, client: ClientId) -> ServerFeatures {
        self.features.get(&client).cloned().unwrap_or_default()
    }

    pub fn key(&self, client: ClientId) -> Option<&ServerKey> {
        self.keys.get(&client)
    }

    /// How many documents the manager believes `client` has open. The UI logs
    /// this when it closes a document, so a shutdown that does not fire can be
    /// traced.
    pub fn open_count(&self, client: ClientId) -> usize {
        self.open.get(&client).map(HashMap::len).unwrap_or(0)
    }

    pub fn id_for(&self, key: &ServerKey) -> Option<ClientId> {
        self.clients.get(key).map(|handle| handle.id)
    }

    /// Send `textDocument/didOpen` and remember the document. When a second
    /// window shows the same file, the server already has it, so only the
    /// count moves.
    pub fn did_open(
        &mut self,
        client: ClientId,
        uri: &str,
        language: &str,
        version: i32,
        text: &str,
    ) {
        let open = self.open.entry(client).or_default();
        let count = open.entry(uri.to_string()).or_insert(0);
        *count += 1;
        if *count > 1 {
            return;
        }
        let params = json!({
            "textDocument": {
                "uri": uri,
                "languageId": language,
                "version": version,
                "text": text,
            }
        });
        self.notify(client, "textDocument/didOpen", params);
    }

    /// Incremental changes. The edits are the buffer's own order; LSP applies
    /// each range to the text the previous one left.
    pub fn did_change_incremental(
        &self,
        client: ClientId,
        uri: &str,
        version: i32,
        edits: &[TextEdit],
    ) {
        let changes: Vec<Value> = edits.iter().map(TextEdit::to_json).collect();
        let params = json!({
            "textDocument": { "uri": uri, "version": version },
            "contentChanges": changes,
        });
        self.notify(client, "textDocument/didChange", params);
    }

    /// Full sync: one change with the whole text.
    pub fn did_change_full(&self, client: ClientId, uri: &str, version: i32, text: &str) {
        let params = json!({
            "textDocument": { "uri": uri, "version": version },
            "contentChanges": [{ "text": text }],
        });
        self.notify(client, "textDocument/didChange", params);
    }

    pub fn did_save(&self, client: ClientId, uri: &str, text: Option<&str>) {
        let params = match text {
            Some(text) => json!({ "textDocument": { "uri": uri }, "text": text }),
            None => json!({ "textDocument": { "uri": uri } }),
        };
        self.notify(client, "textDocument/didSave", params);
    }

    /// Send one request and return its JSON-RPC id. The response arrives as
    /// [`ServerEvent::Response`]; the UI keeps the id to match it.
    pub fn request(&mut self, client: ClientId, method: &str, params: Value) -> Option<i64> {
        if !self.clients.values().any(|handle| handle.id == client) {
            return None;
        }
        let id = self.next_request_id;
        self.next_request_id += 1;
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.send(client, &message.to_string());
        Some(id)
    }

    /// `$/cancelRequest` for a request the UI may later have outstanding.
    pub fn cancel_request(&self, client: ClientId, id: i64) {
        self.notify(client, "$/cancelRequest", json!({ "id": id }));
    }

    /// `didClose`, then `shutdown`/`exit` when this was the server's last
    /// document.
    pub fn did_close(&mut self, client: ClientId, uri: &str) {
        let (last, still_open) = match self.open.get_mut(&client) {
            Some(open) => match open.get_mut(uri) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    (false, true)
                }
                Some(_) => {
                    open.remove(uri);
                    (open.is_empty(), false)
                }
                None => (open.is_empty(), false),
            },
            None => (true, false),
        };
        if !still_open {
            self.notify(
                client,
                "textDocument/didClose",
                json!({ "textDocument": { "uri": uri } }),
            );
        }
        if last {
            self.states.insert(client, ClientState::Stopped);
            self.stop_client(client);
        }
    }

    /// The `lsp.stop` command and window close: ask every client to shut
    /// down. The 2 s kill lives in the supervisor, so this returns at once.
    pub fn stop_all(&mut self) {
        let ids: Vec<ClientId> = self.clients.values().map(|handle| handle.id).collect();
        for id in ids {
            self.stop_client(id);
        }
    }

    /// Stop and forget the server at `key`; the caller reattaches its
    /// documents, which starts a fresh process with a fresh crash count.
    pub fn stop_key(&mut self, key: &ServerKey) -> Option<ClientId> {
        let handle = self.clients.remove(key)?;
        let id = handle.id;
        let _ = handle.control.send(Control::Stop);
        self.states.insert(id, ClientState::Stopped);
        self.forget(id);
        Some(id)
    }

    pub fn stop_language(&mut self, language: &str) -> Vec<ClientId> {
        let keys: Vec<ServerKey> = self
            .clients
            .keys()
            .filter(|key| key.language == language)
            .cloned()
            .collect();
        keys.iter().filter_map(|key| self.stop_key(key)).collect()
    }

    fn stop_client(&mut self, client: ClientId) {
        if let Some(handle) = self.clients.values().find(|handle| handle.id == client) {
            let _ = handle.control.send(Control::Stop);
        }
    }

    fn notify(&self, client: ClientId, method: &str, params: Value) {
        let message = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.send(client, &message.to_string());
    }

    fn send(&self, client: ClientId, message: &str) {
        let Some(handle) = self.clients.values().find(|handle| handle.id == client) else {
            return;
        };
        let _ = handle.control.send(Control::Send(frame::encode(message)));
    }
}

fn supervise(
    id: ClientId,
    key: ServerKey,
    name: String,
    spec: ServerSpec,
    events: Sender<ServerEvent>,
    control: ControlReceiver<Control>,
    backoff: Backoff,
) {
    let mut crashes: Vec<Instant> = Vec::new();
    loop {
        let (mut child, outgoing) = match start_process(&spec, id, name.clone(), events.clone()) {
            Ok(parts) => parts,
            Err(error) => {
                let _ = events.try_send(ServerEvent::Failed {
                    client: id,
                    key,
                    name,
                    message: format!("cannot start {}: {error}", spec.command.join(" ")),
                });
                return;
            }
        };
        let _ = events.try_send(ServerEvent::Started {
            client: id,
            key: key.clone(),
            name: name.clone(),
            command: spec.command.join(" "),
            startup_note: spec.startup_note.clone(),
        });
        let initialize = initialize_message(&spec);
        let _ = outgoing.try_send(frame::encode(&initialize));

        let mut stopping = false;
        let mut kill_at: Option<Instant> = None;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(error) => {
                    let _ = events.try_send(ServerEvent::Failed {
                        client: id,
                        key: key.clone(),
                        name: name.clone(),
                        message: format!("cannot watch the server: {error}"),
                    });
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
            match control.recv_timeout(Duration::from_millis(25)) {
                Ok(Control::Send(bytes)) => {
                    // A message that arrives after the process died is dropped;
                    // the supervisor is about to report the crash.
                    let _ = outgoing.try_send(bytes);
                }
                Ok(Control::Stop) => {
                    if !stopping {
                        stopping = true;
                        let shutdown = json!({
                            "jsonrpc": "2.0",
                            "id": SHUTDOWN_ID,
                            "method": "shutdown",
                            "params": null,
                        });
                        let _ = outgoing.try_send(frame::encode(&shutdown.to_string()));
                        kill_at = Some(Instant::now() + SHUTDOWN_GRACE);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                // Told to stop and then forgotten, as `stop_key` does: it
                // keeps its grace, and the loop collects it when it's done.
                Err(mpsc::RecvTimeoutError::Disconnected) if stopping => {
                    thread::sleep(Duration::from_millis(25));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // Without the wait it stays a zombie until the app quits.
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = events.try_send(ServerEvent::Stopped {
                        client: id,
                        key,
                        name,
                    });
                    return;
                }
            }
            if let Some(deadline) = kill_at
                && Instant::now() >= deadline
            {
                let _ = child.kill();
                kill_at = None;
            }
        }
        drop(outgoing);

        if stopping {
            let _ = events.try_send(ServerEvent::Stopped {
                client: id,
                key,
                name,
            });
            return;
        }

        let now = Instant::now();
        crashes.retain(|crash| now.duration_since(*crash) < backoff.window);
        crashes.push(now);
        if crashes.len() >= 3 {
            let _ = events.try_send(ServerEvent::Crashed {
                client: id,
                key: key.clone(),
                name: name.clone(),
                restart_in_ms: None,
                gave_up: true,
            });
            return;
        }
        let delay = backoff.delays[(crashes.len() - 1).min(2)];
        let _ = events.try_send(ServerEvent::Crashed {
            client: id,
            key: key.clone(),
            name: name.clone(),
            restart_in_ms: Some(delay.as_millis() as u64),
            gave_up: false,
        });
        let deadline = Instant::now() + delay;
        while Instant::now() < deadline {
            match control.recv_timeout(Duration::from_millis(25)) {
                Ok(Control::Send(_)) => {}
                Ok(Control::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = events.try_send(ServerEvent::Stopped {
                        client: id,
                        key,
                        name,
                    });
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn start_process(
    spec: &ServerSpec,
    id: ClientId,
    name: String,
    events: Sender<ServerEvent>,
) -> io::Result<(Child, Sender<Vec<u8>>)> {
    let mut command = Command::new(&spec.command[0]);
    command
        .args(&spec.command[1..])
        .current_dir(&spec.key.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("the server has no stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("the server has no stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("the server has no stderr"))?;

    let (outgoing, outgoing_rx) = async_channel::unbounded::<Vec<u8>>();
    let writer_events = events.clone();
    let writer_name = name.clone();
    let _writer = thread::Builder::new()
        .name(format!("gt-lsp-write-{id}"))
        .spawn(move || {
            use std::io::Write;
            let mut stdin = stdin;
            while let Ok(bytes) = outgoing_rx.recv_blocking() {
                if let Err(error) = stdin.write_all(&bytes).and_then(|()| stdin.flush()) {
                    let _ = writer_events.try_send(ServerEvent::Stderr {
                        client: id,
                        name: writer_name,
                        line: format!("write failed: {error}"),
                    });
                    return;
                }
                let _ = writer_events.try_send(ServerEvent::Traffic {
                    client: id,
                    name: writer_name.clone(),
                    outgoing: true,
                    summary: summarize_frame(&bytes),
                });
            }
        })?;

    let reader_events = events.clone();
    let reader_name = name.clone();
    let reader_outgoing = outgoing.clone();
    let key = spec.key.clone();
    let settings = spec.settings.clone();
    let _reader = thread::Builder::new()
        .name(format!("gt-lsp-read-{id}"))
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match frame::read_message(&mut reader) {
                    Ok(Some(text)) => {
                        let _ = reader_events.try_send(ServerEvent::Traffic {
                            client: id,
                            name: reader_name.clone(),
                            outgoing: false,
                            summary: summarize(text.as_bytes()),
                        });
                        handle_incoming(
                            &text,
                            id,
                            &key,
                            &reader_name,
                            &reader_outgoing,
                            &reader_events,
                            settings.as_ref(),
                        );
                    }
                    Ok(None) => return,
                    Err(error) => {
                        let _ = reader_events.try_send(ServerEvent::Stderr {
                            client: id,
                            name: reader_name,
                            line: format!("read failed: {error}"),
                        });
                        return;
                    }
                }
            }
        })?;

    let stderr_events = events;
    let stderr_name = name.clone();
    let _stderr = thread::Builder::new()
        .name(format!("gt-lsp-stderr-{id}"))
        .spawn(move || {
            use std::io::BufRead;
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                let Ok(line) = line else {
                    return;
                };
                let _ = stderr_events.try_send(ServerEvent::Stderr {
                    client: id,
                    name: stderr_name.clone(),
                    line,
                });
            }
        })?;

    Ok((child, outgoing))
}

/// One JSON-RPC message from the server: a response to our initialize or
/// shutdown, a request we must answer, or a notification we handle.
fn handle_incoming(
    text: &str,
    id: ClientId,
    key: &ServerKey,
    name: &str,
    outgoing: &Sender<Vec<u8>>,
    events: &Sender<ServerEvent>,
    settings: Option<&Value>,
) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        let _ = events.try_send(ServerEvent::LogMessage {
            client: id,
            name: name.to_string(),
            message: "the server sent invalid JSON".to_string(),
        });
        return;
    };
    if let Some(method) = value.get("method").and_then(Value::as_str) {
        if let Some(request_id) = value.get("id") {
            if method == "workspace/applyEdit" {
                let request = ApplyEditRequest {
                    client: id,
                    params: value.get("params").cloned().unwrap_or(Value::Null),
                    id: request_id.clone(),
                    outgoing: outgoing.clone(),
                };
                if events
                    .try_send(ServerEvent::ApplyEdit(request.clone()))
                    .is_err()
                {
                    request.respond(Err("The editor could not receive the workspace edit"));
                }
                return;
            }
            let result = match method {
                "workspace/configuration" => {
                    let count = value
                        .get("params")
                        .and_then(|params| params.get("items"))
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0);
                    // nixd asks for its section and expects an object even
                    // when the editor has no settings to supply.
                    let default =
                        if key.language == "nix" && matches!(name, "nixd" | "nixd-unwrapped") {
                            json!({})
                        } else {
                            Value::Null
                        };
                    Value::Array(vec![settings.cloned().unwrap_or(default); count])
                }
                // The M3a client creates no work-done progress and registers no
                // dynamic capability; acknowledging is the honest answer.
                "window/workDoneProgress/create" | "client/registerCapability" => Value::Null,
                _ => Value::Null,
            };
            let reply = json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "result": result,
            });
            let _ = outgoing.try_send(frame::encode(&reply.to_string()));
            return;
        }
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(params) = value.get("params").cloned() else {
                    return;
                };
                match serde_json::from_value::<PublishDiagnosticsParams>(params) {
                    Ok(params) => {
                        let _ = events.try_send(ServerEvent::Diagnostics {
                            client: id,
                            key: key.clone(),
                            name: name.to_string(),
                            uri: params.uri.as_str().to_string(),
                            version: params.version,
                            diagnostics: params.diagnostics,
                        });
                    }
                    Err(error) => {
                        let _ = events.try_send(ServerEvent::LogMessage {
                            client: id,
                            name: name.to_string(),
                            message: format!("bad publishDiagnostics: {error}"),
                        });
                    }
                }
            }
            "window/logMessage" | "window/showMessage" => {
                let message = value
                    .get("params")
                    .and_then(|params| params.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let _ = events.try_send(ServerEvent::LogMessage {
                    client: id,
                    name: name.to_string(),
                    message: message.to_string(),
                });
            }
            // $/progress, telemetry and other optional notifications have no
            // M3a consumer.
            _ => {}
        }
        return;
    }

    let Some(response_id) = value.get("id").and_then(Value::as_i64) else {
        return;
    };
    if response_id == INITIALIZE_ID {
        match value.get("result").cloned() {
            Some(result) => match serde_json::from_value::<InitializeResult>(result) {
                Ok(result) => {
                    let (sync, save_include_text) = capabilities(&result.capabilities);
                    let features = ServerFeatures::from_capabilities(&result.capabilities);
                    let initialized = json!({
                        "jsonrpc": "2.0",
                        "method": "initialized",
                        "params": {},
                    });
                    let _ = outgoing.try_send(frame::encode(&initialized.to_string()));
                    let _ = events.try_send(ServerEvent::Ready {
                        client: id,
                        key: key.clone(),
                        name: name.to_string(),
                        sync,
                        save_include_text,
                        features,
                    });
                }
                Err(error) => {
                    let _ = events.try_send(ServerEvent::Failed {
                        client: id,
                        key: key.clone(),
                        name: name.to_string(),
                        message: format!("bad initialize result: {error}"),
                    });
                }
            },
            None => {
                let message = value
                    .get("error")
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| "initialize failed".to_string());
                let _ = events.try_send(ServerEvent::Failed {
                    client: id,
                    key: key.clone(),
                    name: name.to_string(),
                    message,
                });
            }
        }
    } else if response_id == SHUTDOWN_ID {
        let exit = json!({ "jsonrpc": "2.0", "method": "exit", "params": null });
        let _ = outgoing.try_send(frame::encode(&exit.to_string()));
    } else if response_id >= FIRST_REQUEST_ID {
        let _ = events.try_send(ServerEvent::Response {
            client: id,
            id: response_id,
            result: value.get("result").cloned(),
            error: value.get("error").cloned(),
        });
    }
}

fn capabilities(capabilities: &ServerCapabilities) -> (SyncKind, bool) {
    match &capabilities.text_document_sync {
        Some(TextDocumentSyncCapability::Kind(kind)) => (sync_kind(*kind), false),
        Some(TextDocumentSyncCapability::Options(options)) => {
            let sync = options.change.map(sync_kind).unwrap_or(SyncKind::None);
            let include_text = matches!(
                &options.save,
                Some(TextDocumentSyncSaveOptions::SaveOptions(save))
                    if save.include_text == Some(true)
            );
            (sync, include_text)
        }
        None => (SyncKind::None, false),
    }
}

fn sync_kind(kind: TextDocumentSyncKind) -> SyncKind {
    if kind == TextDocumentSyncKind::INCREMENTAL {
        SyncKind::Incremental
    } else if kind == TextDocumentSyncKind::FULL {
        SyncKind::Full
    } else {
        SyncKind::None
    }
}

fn initialize_message(spec: &ServerSpec) -> String {
    // A folder URI conventionally ends in `/`; marksman parses the root path
    // from it and warned that a slashless folder was "bogus".
    let root_uri = format!("{}/", file_uri(&spec.key.root).trim_end_matches('/'));
    let folder_name = spec
        .key
        .root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| spec.key.root.to_string_lossy().into_owned());
    let mut params = json!({
        "processId": std::process::id(),
        "clientInfo": { "name": crate::APP_NAME, "version": crate::VERSION },
        "rootUri": root_uri,
        "capabilities": {
            "general": { "positionEncodings": ["utf-16"] },
            "textDocument": {
                "synchronization": {
                    "dynamicRegistration": false,
                    "willSave": false,
                    "willSaveWaitUntil": false,
                    "didSave": true,
                },
                "completion": {
                    "dynamicRegistration": false,
                    "snippetSupport": true,
                    "documentationFormat": ["markdown", "plaintext"],
                    "resolveSupport": { "properties": ["documentation", "detail"] },
                    "insertReplaceSupport": true,
                    "contextSupport": true,
                },
                "hover": {
                    "dynamicRegistration": false,
                    "contentFormat": ["markdown", "plaintext"],
                },
                "documentSymbol": {
                    "hierarchicalDocumentSymbolSupport": true,
                    "symbolKind": { "valueSet": (1..=26).collect::<Vec<_>>() },
                },
                "definition": { "linkSupport": true },
                "references": {},
                "rename": { "prepareSupport": true },
                "formatting": {},
                "rangeFormatting": {},
                "signatureHelp": {
                    "dynamicRegistration": false,
                    "contextSupport": true,
                    "signatureInformation": {
                        "documentationFormat": ["markdown", "plaintext"],
                        "parameterInformation": { "labelOffsetSupport": true },
                        "activeParameterSupport": true,
                    },
                },
            },
            "workspace": {
                "workspaceFolders": true,
                "configuration": true,
                "applyEdit": true,
                "workspaceEdit": {
                    "documentChanges": true,
                    "resourceOperations": [],
                    "failureHandling": "abort",
                },
            }
        },
        "workspaceFolders": [{ "uri": root_uri, "name": folder_name }],
    });
    if let Some(settings) = &spec.settings {
        params["initializationOptions"] = settings.clone();
    }
    json!({
        "jsonrpc": "2.0",
        "id": INITIALIZE_ID,
        "method": "initialize",
        "params": params,
    })
    .to_string()
}

/// Log a message's method and id, never its whole body: `didChange` can carry
/// a megabyte of text and the log is read by a human.
fn summarize_frame(bytes: &[u8]) -> String {
    if let Some(start) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
        return summarize(&bytes[start + 4..]);
    }
    summarize(bytes)
}

fn summarize(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return truncate(&text, 160);
    };
    let id = value
        .get("id")
        .map(|id| id.to_string())
        .unwrap_or_else(|| "-".to_string());
    if let Some(method) = value.get("method").and_then(Value::as_str) {
        if value.get("id").is_some() {
            format!("request {method} id {id}")
        } else {
            format!("notification {method}")
        }
    } else if value.get("error").is_some() {
        format!("response id {id} error")
    } else {
        format!("response id {id}")
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let cut: String = text.chars().take(limit).collect();
    format!("{cut}…")
}

/// The `PATH` the table should search. Tests pass a scratch value directly.
pub fn default_path_env() -> Option<std::ffi::OsString> {
    std::env::var_os("PATH")
}

/// Used by the live run and Settings: whether a language's program is there.
pub fn language_available(language: &str, path: Option<&OsStr>) -> bool {
    super::servers::builtin_command(language, path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ServerSpec {
        ServerSpec {
            key: ServerKey {
                language: "rust".to_string(),
                root: PathBuf::from("/tmp/gimbal-text-lsp-init"),
            },
            command: vec!["rust-analyzer".to_string()],
            settings: Some(serde_json::json!({ "check": true })),
            startup_note: None,
        }
    }

    #[test]
    fn initialize_declares_m3c_capabilities_without_resource_operations() {
        let message: Value = serde_json::from_str(&initialize_message(&spec())).unwrap();
        let capabilities = &message["params"]["capabilities"];
        let text = &capabilities["textDocument"];
        assert_eq!(text["definition"]["linkSupport"], true);
        assert_eq!(
            text["documentSymbol"]["hierarchicalDocumentSymbolSupport"],
            true
        );
        assert_eq!(
            text["documentSymbol"]["symbolKind"]["valueSet"],
            json!((1..=26).collect::<Vec<_>>())
        );
        assert_eq!(text["rename"]["prepareSupport"], true);
        for key in ["references", "formatting", "rangeFormatting"] {
            assert!(text[key].is_object());
        }
        let workspace = &capabilities["workspace"];
        assert_eq!(workspace["applyEdit"], true);
        assert_eq!(
            workspace["workspaceEdit"],
            json!({
                "documentChanges": true, "resourceOperations": [], "failureHandling": "abort"
            })
        );
    }

    #[test]
    fn initialize_declares_utf16_text_sync_and_a_folder_uri() {
        let message: Value =
            serde_json::from_str(&initialize_message(&spec())).expect("valid JSON");
        assert_eq!(message["method"], "initialize");
        assert_eq!(
            message["params"]["capabilities"]["general"]["positionEncodings"][0],
            "utf-16"
        );
        assert_eq!(
            message["params"]["capabilities"]["textDocument"]["synchronization"]["didSave"],
            true
        );
        assert_eq!(
            message["params"]["rootUri"],
            "file:///tmp/gimbal-text-lsp-init/"
        );
        assert_eq!(
            message["params"]["workspaceFolders"][0]["uri"],
            "file:///tmp/gimbal-text-lsp-init/"
        );
        assert_eq!(message["params"]["initializationOptions"]["check"], true);
    }

    #[test]
    fn the_sync_kinds_match_the_servers_capability() {
        assert_eq!(
            sync_kind(TextDocumentSyncKind::INCREMENTAL),
            SyncKind::Incremental
        );
        assert_eq!(sync_kind(TextDocumentSyncKind::FULL), SyncKind::Full);
        assert_eq!(sync_kind(TextDocumentSyncKind::NONE), SyncKind::None);
    }

    #[test]
    fn a_message_summary_names_its_method_and_id() {
        assert_eq!(
            summarize(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
            "request initialize id 1"
        );
        assert_eq!(
            summarize(br#"{"jsonrpc":"2.0","method":"textDocument/didOpen"}"#),
            "notification textDocument/didOpen"
        );
        assert_eq!(
            summarize(br#"{"jsonrpc":"2.0","id":2,"result":null}"#),
            "response id 2"
        );
        let framed = frame::encode(r#"{"jsonrpc":"2.0","id":3,"method":"shutdown"}"#);
        assert_eq!(summarize_frame(&framed), "request shutdown id 3");
    }
}
