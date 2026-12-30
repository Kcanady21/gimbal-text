// SPDX-License-Identifier: GPL-3.0-or-later
//! Drives the real client against the fake server: the handshake, diagnostics,
//! incremental sync, the crash back-off and shutdown.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use gt_core::lsp::{
    Backoff, ClientState, LspManager, ServerEvent, ServerKey, ServerSpec, SyncKind, TextEdit,
};

fn fake_server() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_gt-lsp-fake"))
}

fn scratch(tag: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("gimbal-text-lsp-fake-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn spec(root: &Path, extra: &[&str]) -> ServerSpec {
    let mut command = vec![fake_server().to_string_lossy().into_owned()];
    command.extend(extra.iter().map(|arg| arg.to_string()));
    ServerSpec {
        key: ServerKey {
            language: "rust".to_string(),
            root: root.to_path_buf(),
        },
        command,
        settings: Some(serde_json::json!({ "fake": true })),
        startup_note: None,
    }
}

fn wait_for(
    manager: &mut LspManager,
    receiver: &Receiver<ServerEvent>,
    what: &str,
    mut matches: impl FnMut(&ServerEvent) -> bool,
) -> ServerEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match receiver.try_recv() {
            Ok(event) => {
                manager.note_event(&event);
                if matches(&event) {
                    return event;
                }
            }
            Err(async_channel::TryRecvError::Empty) => {}
            Err(async_channel::TryRecvError::Closed) => panic!("the event channel closed"),
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {what}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn initialize_open_diagnostics_incremental_sync_and_shutdown() {
    let root = scratch("lifecycle");
    let mut manager = LspManager::with_backoff(Backoff {
        delays: [
            Duration::from_millis(50),
            Duration::from_millis(50),
            Duration::from_millis(50),
        ],
        window: Duration::from_secs(60),
    });
    let receiver = manager.receiver();
    let fake_log = root.join("fake.log");
    let id = manager.ensure(spec(
        &root,
        &["--log", fake_log.to_str().unwrap_or_default()],
    ));

    let event = wait_for(&mut manager, &receiver, "Started", |event| {
        matches!(event, ServerEvent::Started { .. })
    });
    assert!(matches!(event, ServerEvent::Started { client, .. } if client == id));

    let ready = wait_for(&mut manager, &receiver, "Ready", |event| {
        matches!(event, ServerEvent::Ready { .. })
    });
    let ServerEvent::Ready {
        sync,
        save_include_text,
        ..
    } = ready
    else {
        unreachable!()
    };
    assert_eq!(sync, SyncKind::Incremental);
    assert!(save_include_text, "the fake asks for text on save");
    assert_eq!(manager.state(id), ClientState::Ready);

    let uri = "file:///tmp/gimbal-text-lsp-fake/main.rs";
    manager.did_open(id, uri, "rust", 1, "café ERR\n你好 WARN\nplain\n");
    let event = wait_for(&mut manager, &receiver, "diagnostics", |event| {
        matches!(event, ServerEvent::Diagnostics { .. })
    });
    let ServerEvent::Diagnostics {
        diagnostics,
        version,
        ..
    } = event
    else {
        unreachable!()
    };
    assert_eq!(version, Some(1));
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].range.start.line, 0);
    assert_eq!(diagnostics[0].range.start.character, 5, "after café ");
    assert_eq!(diagnostics[0].range.end.character, 8);
    assert_eq!(diagnostics[1].range.start.line, 1);
    assert_eq!(diagnostics[1].range.start.character, 3, "after 你好 ");

    // Replace ERR with OK, then insert an emoji line at the end. Both ranges
    // count UTF-16 units, not bytes or characters.
    let edits = vec![
        TextEdit::new(0, 5, 0, 8, "OK"),
        TextEdit::new(2, 0, 2, 0, "😀 done\n"),
    ];
    manager.did_change_incremental(id, uri, 2, &edits);
    // Its copy comes on stderr and its report on stdout, through a thread
    // each. Either can be first.
    let mut copied = false;
    let mut report = None;
    let event = wait_for(
        &mut manager,
        &receiver,
        "the fake's document copy and diagnostics version 2",
        |event| {
            match event {
                ServerEvent::Stderr { line, .. } => {
                    copied |= line.contains("fake: doc")
                        && line.contains("v2")
                        && line.contains("café OK")
                        && line.contains("😀 done");
                }
                ServerEvent::Diagnostics {
                    version: Some(2), ..
                } => report = Some(event.clone()),
                _ => {}
            }
            copied && report.is_some()
        },
    );
    let event = report.unwrap_or(event);
    let ServerEvent::Diagnostics { diagnostics, .. } = event else {
        unreachable!()
    };
    assert_eq!(diagnostics.len(), 1, "only WARN remains");
    assert_eq!(diagnostics[0].range.start.line, 1);

    manager.did_close(id, uri);
    assert_eq!(manager.open_count(id), 0, "the last document is released");
    wait_for(&mut manager, &receiver, "Stopped", |event| {
        matches!(event, ServerEvent::Stopped { .. })
    });
    assert_eq!(manager.state(id), ClientState::Stopped);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn three_crashes_in_the_window_stop_the_restarts() {
    let root = scratch("crash");
    let mut manager = LspManager::with_backoff(Backoff {
        delays: [
            Duration::from_millis(20),
            Duration::from_millis(20),
            Duration::from_millis(20),
        ],
        window: Duration::from_secs(60),
    });
    let receiver = manager.receiver();
    let id = manager.ensure(spec(&root, &["--crash-after", "2"]));

    // initialize (1) and initialized (2): the fake exits after answering
    // initialized, before any document is opened.
    for crash in 1..=3 {
        wait_for(&mut manager, &receiver, "Ready before the crash", |event| {
            matches!(event, ServerEvent::Ready { .. })
        });
        let event = wait_for(&mut manager, &receiver, "a crash", |event| {
            matches!(event, ServerEvent::Crashed { .. })
        });
        let ServerEvent::Crashed {
            restart_in_ms,
            gave_up,
            ..
        } = event
        else {
            unreachable!()
        };
        if crash < 3 {
            assert!(!gave_up, "crash {crash} should restart");
            assert!(restart_in_ms.is_some());
        } else {
            assert!(gave_up, "the third crash in the window stops restarts");
            assert!(restart_in_ms.is_none());
        }
    }
    assert_eq!(manager.state(id), ClientState::Crashed);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_full_sync_server_gets_the_whole_text() {
    let root = scratch("full");
    let mut manager = LspManager::with_backoff(Backoff::default());
    let receiver = manager.receiver();
    let id = manager.ensure(spec(&root, &["--full-sync"]));
    let ServerEvent::Ready { sync, .. } = wait_for(&mut manager, &receiver, "Ready", |event| {
        matches!(event, ServerEvent::Ready { .. })
    }) else {
        unreachable!()
    };
    assert_eq!(sync, SyncKind::Full);

    let uri = "file:///tmp/gimbal-text-lsp-fake/full.txt";
    manager.did_open(id, uri, "rust", 1, "one\n");
    manager.did_change_full(id, uri, 2, "one\n😀 two\nERR\n");
    wait_for(&mut manager, &receiver, "the full text", |event| {
        matches!(event, ServerEvent::Stderr { line, .. }
            if line.contains("fake: doc")
                && line.contains("v2")
                && line.contains("😀 two")
                && line.contains("ERR"))
    });
    manager.stop_all();
    wait_for(&mut manager, &receiver, "Stopped", |event| {
        matches!(event, ServerEvent::Stopped { .. })
    });
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn completion_hover_signature_resolve_and_cancel_flow() {
    use gt_core::lsp::requests;
    use serde_json::json;

    let root = scratch("m3b");
    let mut manager = LspManager::with_backoff(Backoff::default());
    let receiver = manager.receiver();
    let id = manager.ensure(spec(&root, &[]));
    let ServerEvent::Ready { features, .. } = wait_for(&mut manager, &receiver, "Ready", |event| {
        matches!(event, ServerEvent::Ready { .. })
    }) else {
        unreachable!()
    };
    assert!(features.completion);
    assert!(features.completion_resolve);
    assert!(features.hover);
    assert!(features.signature_help);
    assert_eq!(features.completion_triggers, [".", ":", "("]);
    assert_eq!(manager.features(id), features);

    let uri = "file:///tmp/gimbal-text-lsp-fake/m3b.rs";
    manager.did_open(id, uri, "rust", 1, "fn main() {\n    fake_call(1, \n}\n");
    let position = json!({
        "textDocument": { "uri": uri },
        "position": { "line": 1, "character": 16 },
    });

    // Completion.
    let request_id = manager
        .request(id, "textDocument/completion", position.clone())
        .expect("a live client takes requests");
    let event = wait_for(
        &mut manager,
        &receiver,
        "the completion response",
        |event| matches!(event, ServerEvent::Response { id: response, .. } if *response == request_id),
    );
    let ServerEvent::Response { result, error, .. } = event else {
        unreachable!()
    };
    assert!(error.is_none());
    let completions = requests::parse_completions(result.as_ref());
    assert_eq!(completions.items.len(), 4);
    assert!(!completions.incomplete);
    assert!(
        completions
            .items
            .iter()
            .any(|item| item.label == "fake_snippet")
    );
    let import = completions
        .items
        .iter()
        .find(|item| item.label == "fake_import")
        .expect("the import item");
    assert!(import.additional_text_edits.is_some());

    // Resolve the first item.
    let item = serde_json::to_value(&completions.items[0]).unwrap();
    let resolve_id = manager
        .request(id, "completionItem/resolve", item)
        .expect("a live client takes requests");
    let event = wait_for(
        &mut manager,
        &receiver,
        "the resolve response",
        |event| matches!(event, ServerEvent::Response { id: response, .. } if *response == resolve_id),
    );
    let ServerEvent::Response { result, .. } = event else {
        unreachable!()
    };
    let resolved = result.expect("a result");
    assert!(
        resolved["documentation"].is_object(),
        "resolve adds docs: {resolved}"
    );

    // Hover over `fake_call`.
    let hover_position = json!({
        "textDocument": { "uri": uri },
        "position": { "line": 1, "character": 6 },
    });
    let hover_id = manager
        .request(id, "textDocument/hover", hover_position)
        .expect("a live client takes requests");
    let event = wait_for(
        &mut manager,
        &receiver,
        "the hover response",
        |event| matches!(event, ServerEvent::Response { id: response, .. } if *response == hover_id),
    );
    let ServerEvent::Response { result, .. } = event else {
        unreachable!()
    };
    let hover = requests::parse_hover(result.as_ref()).expect("hover content");
    assert!(hover.text().contains("<b>hostile</b>"), "{}", hover.text());
    assert!(hover.is_markdown());

    // Signature help after one comma.
    let signature_id = manager
        .request(id, "textDocument/signatureHelp", position)
        .expect("a live client takes requests");
    let event = wait_for(
        &mut manager,
        &receiver,
        "the signature response",
        |event| matches!(event, ServerEvent::Response { id: response, .. } if *response == signature_id),
    );
    let ServerEvent::Response { result, .. } = event else {
        unreachable!()
    };
    let help = requests::parse_signature_help(result.as_ref()).expect("signature help");
    assert_eq!(help.signatures.len(), 2);
    assert_eq!(help.active_parameter, Some(1));
    let signature = requests::active_signature(&help).expect("an active signature");
    let parameter = &signature.parameters.as_ref().expect("parameters")[1];
    let parts =
        requests::signature_parts(&signature.label, parameter).expect("the second parameter");
    assert_eq!(parts.parameter, "count: i32");

    // Cancelling a request reaches the server.
    let cancelled = manager
        .request(
            id,
            "textDocument/hover",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": 1, "character": 6 },
            }),
        )
        .expect("a live client takes requests");
    manager.cancel_request(id, cancelled);
    wait_for(&mut manager, &receiver, "the cancellation", |event| {
        matches!(event, ServerEvent::Stderr { line, .. }
                if line.contains("fake: cancel") && line.contains(&cancelled.to_string()))
    });

    manager.stop_all();
    wait_for(&mut manager, &receiver, "Stopped", |event| {
        matches!(event, ServerEvent::Stopped { .. })
    });
    let _ = std::fs::remove_dir_all(root);
}

/// A server that was told to stop and then forgotten, as Restart Language
/// Server does, stayed in the process table until the app quit.
#[test]
fn a_restarted_server_leaves_no_zombie() {
    let root = scratch("zombie");
    let mut manager = LspManager::new();
    let receiver = manager.receiver();
    for _ in 0..2 {
        let spec = spec(&root, &[]);
        let key = spec.key.clone();
        manager.ensure(spec);
        wait_for(&mut manager, &receiver, "Ready", |event| {
            matches!(event, ServerEvent::Ready { .. })
        });
        manager.stop_key(&key);
        wait_for(&mut manager, &receiver, "Stopped", |event| {
            matches!(event, ServerEvent::Stopped { .. })
        });
    }
    let me = std::process::id().to_string();
    let zombies = || -> Vec<String> {
        std::fs::read_dir("/proc")
            .expect("/proc")
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
            .filter(|stat| {
                // After the name in parentheses: state, then parent.
                let mut rest = stat.rsplit(") ").next().unwrap_or("").split(' ');
                rest.next() == Some("Z") && rest.next() == Some(me.as_str())
            })
            .collect()
    };
    // The other tests here have servers too, which are dead for a moment
    // before they are collected.
    let deadline = Instant::now() + Duration::from_secs(3);
    while !zombies().is_empty() {
        assert!(Instant::now() < deadline, "{:?}", zombies());
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A server that is told to stop while it starts still answers that it's
/// ready. The next file must not be opened on it.
#[test]
fn a_server_stopped_while_starting_stays_stopped() {
    let root = scratch("early-stop");
    let mut manager = LspManager::new();
    let receiver = manager.receiver();
    // Its last file closed, and Restart Language Server.
    for restart in [false, true] {
        let spec = spec(&root, &[]);
        let key = spec.key.clone();
        let first = manager.ensure(spec.clone());
        if restart {
            manager.stop_key(&key);
        } else {
            manager.did_close(first, "file:///a.rs");
        }
        assert_eq!(manager.state(first), ClientState::Stopped);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut said_ready = false;
        loop {
            assert!(Instant::now() < deadline, "no Stopped event");
            let Ok(event) = receiver.try_recv() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            manager.note_event(&event);
            assert_eq!(manager.state(first), ClientState::Stopped, "{event:?}");
            said_ready |= matches!(event, ServerEvent::Ready { .. });
            if matches!(event, ServerEvent::Stopped { .. }) {
                break;
            }
        }
        assert!(said_ready, "this one stopped before it could say so");
        assert_ne!(manager.ensure(spec), first);
        manager.stop_key(&key);
        wait_for(&mut manager, &receiver, "Stopped", |event| {
            matches!(event, ServerEvent::Stopped { .. })
        });
    }
    let _ = std::fs::remove_dir_all(&root);
}
