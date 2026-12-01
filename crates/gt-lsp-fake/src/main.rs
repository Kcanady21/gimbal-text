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
  }
}"#;

struct Doc {
    text: String,
    version: i32,
}

struct Options {
    crash_after: Option<u32>,
    full_sync: bool,
    log: Option<File>,
}

fn main() {
    let mut options = Options {
        crash_after: None,
        full_sync: false,
        log: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--crash-after" => {
                options.crash_after = args.next().and_then(|value| value.parse().ok());
            }
            "--full-sync" => options.full_sync = true,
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
