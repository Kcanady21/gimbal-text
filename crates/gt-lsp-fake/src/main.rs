// SPDX-License-Identifier: GPL-3.0-or-later
//! A tiny stdio language server for the tests.
//!
//! It answers `initialize`, stores the document it is sent, and publishes one
//! diagnostic per line that contains `ERR`, `WARN`, `HINT` or `UNNECESSARY`.
//! The ranges are UTF-16, so a line with `café` or an emoji exercises the
//! client's conversion. Every message is logged to stderr (and to `--log`),
//! and `--crash-after N` exits after N messages so the restart path can be
//! driven without a broken real server.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

const CAPABILITIES: &str = r#"{
  "positionEncoding": "utf-16",
  "textDocumentSync": {
    "openClose": true,
    "change": 2,
    "save": { "includeText": true }
  },
  "completionProvider": {
    "resolveProvider": true,
    "triggerCharacters": [".", ":", "("]
  },
  "hoverProvider": true,
  "documentSymbolProvider": true,
  "definitionProvider": true,
  "referencesProvider": true,
  "renameProvider": { "prepareProvider": true },
  "documentFormattingProvider": true,
  "documentRangeFormattingProvider": true,
  "signatureHelpProvider": {
    "triggerCharacters": ["(", ","],
    "retriggerCharacters": [","]
  }
}"#;

struct Doc {
    text: String,
    version: i32,
}

struct Options {
    crash_after: Option<u32>,
    full_sync: bool,
    flat_symbols: bool,
    no_symbols: bool,
    /// Never answer a completion, as a server that hangs doesn't.
    mute_completions: bool,
    symbol_delay_ms: Option<u64>,
    log: Option<File>,
}

fn main() {
    let mut options = Options {
        crash_after: None,
        full_sync: false,
        flat_symbols: false,
        no_symbols: false,
        mute_completions: false,
        symbol_delay_ms: None,
        log: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--crash-after" => {
                options.crash_after = args.next().and_then(|value| value.parse().ok());
            }
            "--full-sync" => options.full_sync = true,
            "--flat-symbols" => options.flat_symbols = true,
            "--no-symbols" => options.no_symbols = true,
            "--mute-completions" => options.mute_completions = true,
            "--delay-first-symbols" => {
                options.symbol_delay_ms = args.next().and_then(|value| value.parse().ok());
            }
            "--log" => {
                if let Some(path) = args.next() {
                    options.log = OpenOptions::new().create(true).append(true).open(path).ok();
                }
            }
            other => log(&mut options, &format!("fake: unknown argument {other:?}")),
        }
    }

    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout();
    let mut docs: HashMap<String, Doc> = HashMap::new();
    let mut messages = 0u32;

    loop {
        let Ok(Some(text)) = read_message(&mut input) else {
            return;
        };
        messages += 1;
        log(&mut options, &format!("fake: recv {text}"));
        let Ok(message) = serde_json::from_str::<Value>(&text) else {
            log(&mut options, "fake: invalid JSON");
            continue;
        };

        if let Some(method) = message.get("method").and_then(Value::as_str) {
            let id = message.get("id").cloned();
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            match method {
                "initialize" => {
                    let capabilities: Value =
                        serde_json::from_str(CAPABILITIES).expect("valid capabilities");
                    let mut capabilities = capabilities;
                    if options.full_sync {
                        capabilities["textDocumentSync"]["change"] = json!(1);
                    }
                    if options.no_symbols {
                        capabilities["documentSymbolProvider"] = json!(false);
                    }
                    reply(
                        &mut output,
                        &mut options,
                        id,
                        json!({
                            "capabilities": capabilities,
                            "serverInfo": { "name": "gt-lsp-fake", "version": "0.1.0" },
                        }),
                    );
                }
                "initialized" => {}
                "shutdown" => reply(&mut output, &mut options, id, Value::Null),
                "exit" => return,
                "textDocument/didOpen" => {
                    let Some(document) = params.get("textDocument") else {
                        continue;
                    };
                    let uri = text_of(document, "uri").to_string();
                    let text = text_of(document, "text").to_string();
                    let version =
                        document.get("version").and_then(Value::as_i64).unwrap_or(0) as i32;
                    log_doc(&mut options, &uri, version, &text);
                    docs.insert(uri.clone(), Doc { text, version });
                    publish(&mut output, &mut options, &uri, &docs[&uri]);
                }
                "textDocument/didChange" => {
                    let Some(document) = params.get("textDocument") else {
                        continue;
                    };
                    let uri = text_of(document, "uri").to_string();
                    let version =
                        document.get("version").and_then(Value::as_i64).unwrap_or(0) as i32;
                    let Some(doc) = docs.get_mut(&uri) else {
                        continue;
                    };
                    if let Some(changes) = params.get("contentChanges").and_then(Value::as_array) {
                        for change in changes {
                            if let Some(range) = change.get("range") {
                                let text = text_of(change, "text");
                                doc.text = apply_change(&doc.text, range, text);
                            } else {
                                doc.text = text_of(change, "text").to_string();
                            }
                        }
                    }
                    doc.version = version;
                    log_doc(&mut options, &uri, version, &doc.text);
                    if let Some(doc) = docs.get(&uri) {
                        publish(&mut output, &mut options, &uri, doc);
                    }
                }
                "textDocument/didSave" => {
                    let Some(document) = params.get("textDocument") else {
                        continue;
                    };
                    let uri = text_of(document, "uri").to_string();
                    if let Some(text) = params.get("text").and_then(Value::as_str)
                        && let Some(doc) = docs.get_mut(&uri)
                    {
                        doc.text = text.to_string();
                    }
                    if let Some(doc) = docs.get(&uri) {
                        publish(&mut output, &mut options, &uri, doc);
                    }
                }
                "textDocument/completion" if options.mute_completions => {}
                "textDocument/completion" => {
                    let items = completion_items(&params);
                    let incomplete = completion_is_incomplete(&params, &docs);
                    log(
                        &mut options,
                        &format!(
                            "fake: completion {} item(s), incomplete {incomplete}",
                            items.len()
                        ),
                    );
                    reply(
                        &mut output,
                        &mut options,
                        id,
                        json!({ "isIncomplete": incomplete, "items": items }),
                    );
                }
                "completionItem/resolve" => {
                    let mut item = params.clone();
                    let label = text_of(&item, "label").to_string();
                    item["detail"] = json!(format!("resolved detail for {label}"));
                    item["documentation"] = json!({
                        "kind": "markdown",
                        "value": format!(
                            "Resolved **docs** for `{label}`.\n\nA list:\n\n- one\n- two"
                        ),
                    });
                    log(&mut options, &format!("fake: resolve {label}"));
                    reply(&mut output, &mut options, id, item);
                }
                "textDocument/hover" => {
                    let (line, character) = position_of(&params);
                    let range = word_range(&docs, &params, line, character);
                    let text = "**fake hover** with `<b>hostile</b> & <script>x</script>` markup";
                    log(&mut options, &format!("fake: hover at {line}:{character}"));
                    reply(
                        &mut output,
                        &mut options,
                        id,
                        json!({
                            "contents": { "kind": "markdown", "value": text },
                            "range": range,
                        }),
                    );
                }
                "textDocument/signatureHelp" => {
                    let (line, character) = position_of(&params);
                    let active = active_comma(&docs, &params, line, character);
                    let help = signature_help(active);
                    log(
                        &mut options,
                        &format!("fake: signature help at {line}:{character}, parameter {active}"),
                    );
                    reply(&mut output, &mut options, id, help);
                }
                "textDocument/documentSymbol" => {
                    if let Some(delay) = options.symbol_delay_ms.take() {
                        std::thread::sleep(std::time::Duration::from_millis(delay));
                    }
                    let result = document_symbols(&params, &docs, options.flat_symbols);
                    reply(&mut output, &mut options, id, result);
                }
                "textDocument/definition" => {
                    let uri = text_of(&params["textDocument"], "uri");
                    let (word, _) = symbol_at(&docs, &params);
                    let locations = add_locations(&docs, uri);
                    let definition = locations.last().cloned().unwrap_or(Value::Null);
                    let result = match word.as_str() {
                        "missing" | "apply_edit" | "apply_resource" => Value::Null,
                        "many" => json!(locations),
                        "link" => json!([{
                            "targetUri": definition["uri"],
                            "targetRange": definition["range"],
                            "targetSelectionRange": definition["range"],
                        }]),
                        _ => definition,
                    };
                    reply(&mut output, &mut options, id, result);
                    if matches!(word.as_str(), "apply_edit" | "apply_resource") {
                        let edits = if word == "apply_edit" {
                            let mut changes: HashMap<String, Vec<Value>> = HashMap::new();
                            for location in locations {
                                changes.entry(text_of(&location, "uri").to_owned()).or_default()
                                    .push(json!({"range": location["range"], "newText": "server_add"}));
                            }
                            json!({"changes": changes})
                        } else {
                            resource_operation(uri)
                        };
                        let request = json!({"jsonrpc": "2.0", "id": word, "method": "workspace/applyEdit", "params": {"edit": edits}});
                        write_message(&mut output, &request.to_string());
                    }
                }
                "textDocument/references" => {
                    let uri = text_of(&params["textDocument"], "uri");
                    let mut locations = add_locations(&docs, uri);
                    if params["context"]["includeDeclaration"] != true {
                        locations.pop();
                    }
                    reply(&mut output, &mut options, id, json!(locations));
                }
                "textDocument/prepareRename" => {
                    let (word, range) = symbol_at(&docs, &params);
                    if let Some(id) = id.as_ref().filter(|_| word == "deny") {
                        let error = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "The fake server refused this rename"}});
                        write_message(&mut output, &error.to_string());
                    } else {
                        let result = if word.is_empty() {
                            Value::Null
                        } else {
                            json!({"range": range, "placeholder": word})
                        };
                        reply(&mut output, &mut options, id, result);
                    }
                }
                "textDocument/rename" => {
                    let uri = text_of(&params["textDocument"], "uri");
                    let name = text_of(&params, "newName");
                    let edit = if name == "resource" {
                        resource_operation(uri)
                    } else {
                        rename_edit(&docs, uri, name)
                    };
                    reply(&mut output, &mut options, id, edit);
                }
                "textDocument/formatting" | "textDocument/rangeFormatting" => {
                    let result = document_for(&docs, &params).map_or(Value::Null, |doc| {
                        if doc.text.contains("// slow-format") {
                            std::thread::sleep(std::time::Duration::from_millis(1_250));
                        }
                        formatting_edits(&doc.text, &params)
                    });
                    reply(&mut output, &mut options, id, result);
                }
                "$/cancelRequest" => {
                    log(
                        &mut options,
                        &format!(
                            "fake: cancel {}",
                            params.get("id").cloned().unwrap_or(Value::Null)
                        ),
                    );
                }
                "textDocument/didClose" => {
                    if let Some(document) = params.get("textDocument") {
                        let uri = text_of(document, "uri");
                        docs.remove(uri);
                        publish(
                            &mut output,
                            &mut options,
                            uri,
                            &Doc {
                                text: String::new(),
                                version: 0,
                            },
                        );
                    }
                }
                other => {
                    if let Some(id) = id {
                        let error = json!({
                            "code": -32601,
                            "message": format!("gt-lsp-fake does not implement {other}"),
                        });
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": error,
                        });
                        write_message(&mut output, &reply.to_string());
                    }
                }
            }
        } else if message.get("id").is_some() {
            // A response to a request this fake made; M3a only uses it to
            // prove the client answers workspace/configuration.
            log(&mut options, &format!("fake: response {message}"));
        }

        if let Some(limit) = options.crash_after
            && messages >= limit
        {
            log(
                &mut options,
                &format!("fake: crashing after {messages} message(s)"),
            );
            std::process::exit(1);
        }
    }
}

/// The word up to the completion position: the label prefix a plain editor
/// would insert over.
fn completion_word(docs: &HashMap<String, Doc>, params: &Value) -> String {
    let (line, character) = position_of(params);
    let Some(doc) = document_for(docs, params) else {
        return String::new();
    };
    let Some(text) = line_text(&doc.text, line) else {
        return String::new();
    };
    let end = utf16_to_byte(text, character);
    let before = &text[..end.min(text.len())];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, ch)| ch.is_alphanumeric() || *ch == '_')
        .map(|(index, _)| index)
        .last()
        .unwrap_or(before.len());
    before[start..].to_string()
}

fn completion_items(params: &Value) -> Vec<Value> {
    let word = text_of(params, "word").to_string();
    let trigger = params
        .get("context")
        .and_then(|context| context.get("triggerCharacter"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut items = vec![
        json!({
            "label": "fake_fn",
            "kind": 3,
            "detail": "fn fake_fn() -> i32",
            "sortText": "1",
        }),
        json!({
            "label": "fake_word",
            "kind": 6,
            "detail": "let fake_word: &str",
            "sortText": "2",
        }),
        json!({
            "label": "fake_snippet",
            "kind": 15,
            "detail": "a snippet",
            "insertTextFormat": 2,
            "insertText": "fn ${1:name}(${2:arg}: ${3:i32}) {\n\t$0\n}",
            "sortText": "3",
        }),
        json!({
            "label": "fake_import",
            "kind": 9,
            "detail": "adds a use line",
            "additionalTextEdits": [{
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 0 },
                },
                "newText": "use fake::Thing;\n",
            }],
            "sortText": "4",
        }),
    ];
    if !word.is_empty() || !trigger.is_empty() {
        items.retain(|item| {
            let label = text_of(item, "label");
            trigger == "."
                || trigger == ":"
                || trigger == "("
                || label.starts_with(&word)
                || word.is_empty()
        });
    }
    items
}

fn completion_is_incomplete(params: &Value, docs: &HashMap<String, Doc>) -> bool {
    // Typing "in" asks for one more round, so a test can see the re-request.
    completion_word(docs, params).starts_with("in")
}

fn signature_help(active: u32) -> Value {
    json!({
        "signatures": [
            {
                "label": "fake_call(name: &str, count: i32)",
                "documentation": { "kind": "markdown", "value": "The **first** overload." },
                "parameters": [
                    { "label": [10, 20], "documentation": { "kind": "markdown", "value": "the name" } },
                    { "label": [22, 32], "documentation": { "kind": "markdown", "value": "how many" } },
                ],
            },
            {
                "label": "fake_call(你好: String)",
                "documentation": { "kind": "markdown", "value": "The **second** overload." },
                "parameters": [
                    { "label": [10, 20], "documentation": { "kind": "markdown", "value": "你好 is one parameter" } },
                ],
            },
        ],
        "activeSignature": 0,
        "activeParameter": active,
    })
}

fn active_comma(docs: &HashMap<String, Doc>, params: &Value, line: u32, character: u32) -> u32 {
    let Some(doc) = document_for(docs, params) else {
        return 0;
    };
    let Some(text) = line_text(&doc.text, line) else {
        return 0;
    };
    let end = utf16_to_byte(text, character);
    let before = &text[..end.min(text.len())];
    let Some(open) = before.rfind('(') else {
        return 0;
    };
    before[open..].matches(',').count() as u32
}

fn symbol_at(docs: &HashMap<String, Doc>, params: &Value) -> (String, Value) {
    let (line, col) = position_of(params);
    let mut range = word_range(docs, params, line, col);
    let Some(text) = document_for(docs, params).and_then(|doc| line_text(&doc.text, line)) else {
        return (String::new(), range);
    };
    let start = utf16_to_byte(
        text,
        range["start"]["character"].as_u64().unwrap_or(0) as u32,
    );
    let cursor = utf16_to_byte(text, col);
    let end = cursor
        + text[cursor..]
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
            .map(char::len_utf8)
            .sum::<usize>();
    range["end"]["character"] = json!(byte_to_utf16(text, end));
    (text[start..end].to_owned(), range)
}

fn range(line: usize, start: u32, end: u32) -> Value {
    json!({"start": {"line": line, "character": start}, "end": {"line": line, "character": end}})
}

/// The fixture has calls in main.rs and a declaration in lib.rs. The
/// declaration is still known to the fake when its tab is closed.
fn add_locations(docs: &HashMap<String, Doc>, uri: &str) -> Vec<Value> {
    let root = uri.rsplit_once('/').map_or(uri, |(root, _)| root);
    let main = format!("{root}/main.rs");
    let lib = format!("{root}/lib.rs");
    let mut locations = Vec::new();
    for (uri, fallback) in [
        (&main, ""),
        (&lib, "pub fn add(a: i32, b: i32) -> i32 { a + b }"),
    ] {
        let text = docs.get(uri).map_or(fallback, |doc| doc.text.as_str());
        for (line, text) in text.lines().enumerate() {
            for (start, _) in text.match_indices("add(") {
                let column = byte_to_utf16(text, start);
                locations.push(json!({"uri": uri, "range": range(line, column, column + 3)}));
            }
        }
    }
    locations
}

fn rename_edit(docs: &HashMap<String, Doc>, uri: &str, name: &str) -> Value {
    let mut changed: std::collections::BTreeMap<String, Vec<Value>> =
        std::collections::BTreeMap::new();
    for location in add_locations(docs, uri) {
        changed
            .entry(text_of(&location, "uri").to_owned())
            .or_default()
            .push(json!({"range": location["range"], "newText": name}));
    }
    let edits: Vec<_> = changed
        .into_iter()
        .map(|(uri, edits)| {
            let version = docs.get(&uri).map(|doc| doc.version);
            let version = if name == "stale" && uri.ends_with("/main.rs") {
                version.map(|version| version - 1)
            } else {
                version
            };
            json!({"textDocument": {"uri": uri, "version": version}, "edits": edits})
        })
        .collect();
    json!({"documentChanges": edits})
}

fn resource_operation(uri: &str) -> Value {
    json!({"documentChanges": [
        {"textDocument": {"uri": uri, "version": null}, "edits": [{"range": range(0, 0, 0), "newText": "unexpected edit"}]},
        {"kind": "create", "uri": format!("{uri}.created")}
    ]})
}

fn formatting_edits(text: &str, params: &Value) -> Value {
    let size = params["options"]["tabSize"].as_u64().unwrap_or(4).min(32) as usize;
    let indent = if params["options"]["insertSpaces"] == true {
        " ".repeat(size)
    } else {
        "\t".to_owned()
    };
    let whole_document = params.get("range").is_none();
    let start = params["range"]["start"]["line"].as_u64().unwrap_or(0) as usize;
    let end = params["range"]["end"]["line"].as_u64().unwrap_or(0) as usize;
    let edits: Vec<_> = text.lines().enumerate().filter_map(|(line, text)| {
        let trimmed = text.trim_start();
        let leading = &text[..text.len() - trimmed.len()];
        (!leading.is_empty() && leading != indent && (whole_document || (start..=end).contains(&line))).then(|| {
            json!({"range": range(line, 0, leading.encode_utf16().count() as u32), "newText": indent})
        })
    }).collect();
    json!(edits)
}

fn document_for<'a>(docs: &'a HashMap<String, Doc>, params: &Value) -> Option<&'a Doc> {
    let uri = params
        .get("textDocument")
        .and_then(|document| document.get("uri"))
        .and_then(Value::as_str)?;
    docs.get(uri)
}

fn position_of(params: &Value) -> (u32, u32) {
    let position = params.get("position");
    (
        position
            .and_then(|position| position.get("line"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
        position
            .and_then(|position| position.get("character"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
    )
}

fn line_text(text: &str, line: u32) -> Option<&str> {
    let start = if line == 0 {
        0
    } else {
        let mut seen = 0;
        let mut start = 0;
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                seen += 1;
                if seen == line {
                    start = index + 1;
                    break;
                }
            }
        }
        start
    };
    let end = text[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(text.len());
    Some(&text[start..end])
}

/// The UTF-16 column of a byte offset within one line.
fn utf16_to_byte(line: &str, column: u32) -> usize {
    if column == 0 {
        return 0;
    }
    let mut units = 0u32;
    for (index, ch) in line.char_indices() {
        let width = if (ch as u32) > 0xFFFF { 2 } else { 1 };
        if units + width > column {
            return index;
        }
        units += width;
        if units == column {
            return index + ch.len_utf8();
        }
    }
    line.len()
}

fn word_range(docs: &HashMap<String, Doc>, params: &Value, line: u32, character: u32) -> Value {
    let empty = json!({
        "start": { "line": line, "character": character },
        "end": { "line": line, "character": character },
    });
    let Some(doc) = document_for(docs, params) else {
        return empty;
    };
    let Some(text) = line_text(&doc.text, line) else {
        return empty;
    };
    let cursor = utf16_to_byte(text, character);
    let before = &text[..cursor.min(text.len())];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, ch)| ch.is_alphanumeric() || *ch == '_')
        .map(|(index, _)| index)
        .last()
        .unwrap_or(cursor);
    json!({
        "start": { "line": line, "character": text[..start].encode_utf16().count() },
        "end": { "line": line, "character": text[..cursor.min(text.len())].encode_utf16().count() },
    })
}

fn document_symbols(params: &Value, docs: &HashMap<String, Doc>, flat: bool) -> Value {
    let uri = text_of(&params["textDocument"], "uri");
    let Some(doc) = docs.get(uri) else {
        return Value::Null;
    };
    let lines: Vec<_> = doc.text.split('\n').collect();
    let last_line = lines.len() - 1;
    let end = json!({"line": last_line, "character": lines[last_line].encode_utf16().count()});
    let start = json!({"line": 0, "character": 0});
    let whole = json!({"start": start, "end": end});
    let top_name = "Server outline";
    let root_name = json!({"start": start, "end": {
        "line": 0, "character": lines[0].encode_utf16().count()
    }});
    let starts: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| line.strip_prefix("## ").map(|heading| (index, heading)))
        .collect();
    let children: Vec<_> = starts
        .iter()
        .enumerate()
        .map(|(index, &(line, heading))| {
            let selection = json!({
                "start": {"line": line, "character": 3},
                "end": {"line": line, "character": lines[line].encode_utf16().count()}
            });
            let end = starts.get(index + 1).map_or_else(
                || end.clone(),
                |&(next, _)| json!({"line": next, "character": 0}),
            );
            if flat {
                json!({
                    "name": heading, "kind": 12, "containerName": top_name,
                    "location": {"uri": uri, "range": selection}
                })
            } else {
                let range = json!({"start": {"line": line, "character": 0}, "end": end});
                json!({
                    "name": heading, "detail": "fake detail", "kind": 12,
                    "range": range, "selectionRange": selection
                })
            }
        })
        .collect();
    if flat {
        let parent = json!({"name": top_name, "kind": 2, "location": {"uri": uri, "range": whole}});
        json!(std::iter::once(parent).chain(children).collect::<Vec<_>>())
    } else {
        json!([{
            "name": top_name, "kind": 2,
            "range": whole, "selectionRange": root_name, "children": children
        }])
    }
}

fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn log(options: &mut Options, line: &str) {
    eprintln!("{line}");
    if let Some(file) = &mut options.log {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

fn log_doc(options: &mut Options, uri: &str, version: i32, text: &str) {
    let escaped = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    log(options, &format!("fake: doc {uri} v{version} {escaped}"));
}

fn reply(output: &mut impl Write, options: &mut Options, id: Option<Value>, result: Value) {
    let Some(id) = id else {
        return;
    };
    let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    log(options, &format!("fake: reply {reply}"));
    write_message(output, &reply.to_string());
}

fn publish(output: &mut impl Write, options: &mut Options, uri: &str, doc: &Doc) {
    let mut diagnostics = Vec::new();
    for (line, text) in doc.text.split('\n').enumerate() {
        for (needle, severity, tag, message) in [
            ("ERR", 1, None, "fake error"),
            ("WARN", 2, None, "fake warning"),
            ("HINT", 4, None, "fake hint"),
            ("UNNECESSARY", 3, Some(1), "fake unnecessary"),
            ("DEPRECATED", 2, Some(2), "fake deprecated"),
        ] {
            let Some(byte) = text.find(needle) else {
                continue;
            };
            let start = byte_to_utf16(text, byte);
            let end = start + needle.encode_utf16().count() as u32;
            let mut diagnostic = json!({
                "range": {
                    "start": { "line": line, "character": start },
                    "end": { "line": line, "character": end },
                },
                "severity": severity,
                "source": "gt-lsp-fake",
                "code": message,
                "message": format!("{message}: {needle}"),
            });
            if let Some(tag) = tag {
                diagnostic["tags"] = json!([tag]);
            }
            diagnostics.push(diagnostic);
        }
    }
    let params = json!({
        "uri": uri,
        "version": doc.version,
        "diagnostics": diagnostics,
    });
    let notification = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": params,
    });
    log(
        options,
        &format!(
            "fake: publish {} diagnostic(s) for {uri} v{}",
            diagnostics_count(&notification),
            doc.version
        ),
    );
    write_message(output, &notification.to_string());
}

fn diagnostics_count(message: &Value) -> usize {
    message
        .get("params")
        .and_then(|params| params.get("diagnostics"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

/// The UTF-16 column of a byte offset in `text` on its line.
fn byte_to_utf16(text: &str, byte: usize) -> u32 {
    text[..byte]
        .chars()
        .map(|ch| if (ch as u32) > 0xFFFF { 2 } else { 1 })
        .sum()
}

/// Apply one ranged change. The range is UTF-16, as the client sends.
fn apply_change(text: &str, range: &Value, replacement: &str) -> String {
    let start = position_to_byte(text, range.get("start"));
    let end = position_to_byte(text, range.get("end"));
    let start = start.min(end).min(text.len());
    let end = end.max(start).min(text.len());
    let mut out = String::with_capacity(text.len() - (end - start) + replacement.len());
    out.push_str(&text[..start]);
    out.push_str(replacement);
    out.push_str(&text[end..]);
    out
}

fn position_to_byte(text: &str, position: Option<&Value>) -> usize {
    let line = position
        .and_then(|position| position.get("line"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let character = position
        .and_then(|position| position.get("character"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(offset) => start += offset + 1,
            None => return text.len(),
        }
    }
    let end = text[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(text.len());
    let line_text = &text[start..end];
    let mut units = 0u32;
    let mut characters = 0usize;
    for ch in line_text.chars() {
        let width = if (ch as u32) > 0xFFFF { 2 } else { 1 };
        if units + width > character {
            break;
        }
        units += width;
        characters += 1;
        if units == character {
            break;
        }
    }
    start
        + line_text
            .chars()
            .take(characters)
            .map(char::len_utf8)
            .sum::<usize>()
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut length = None;
    let mut first = true;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return if first {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "closed inside a header",
                ))
            };
        }
        first = false;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse().ok();
        }
    }
    let Some(length) = length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "no Content-Length",
        ));
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

fn write_message(writer: &mut impl Write, text: &str) {
    let _ = write!(writer, "Content-Length: {}\r\n\r\n{text}", text.len());
    let _ = writer.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_uses_utf16_columns() {
        let text = "café 😀 ERR";
        let range = json!({
            "start": { "line": 0, "character": 8 },
            "end": { "line": 0, "character": 11 },
        });
        // Columns 8..11 are "ERR": café = 4, space = 1, emoji = 2, space = 1.
        assert_eq!(apply_change(text, &range, "OK"), "café 😀 OK");
    }
}
