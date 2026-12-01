// SPDX-License-Identifier: GPL-3.0-or-later
//! The language-server client: protocol framing, the server table, document
//! positions and the process management. No GTK.
//!
//! M3a implements the client and diagnostics only. The capability block sent
//! to a server therefore declares text sync (incremental or full, UTF-16
//! positions) and nothing else; M3b–M3d add their capabilities as they land.

pub mod client;
pub mod features;
pub mod frame;
pub mod position;
pub mod requests;
pub mod servers;
pub mod sync;

pub use client::{
    Backoff, ClientId, ClientState, LspManager, ServerEvent, ServerKey, ServerSpec, SyncKind,
};
pub use features::ServerFeatures;
pub use requests::Markup;
pub use sync::TextEdit;

use std::path::Path;

/// The URI a language server uses for a filesystem path. Every byte outside
/// the URI path's unreserved set is percent-encoded, so spaces and non-ASCII
/// names round-trip through `publishDiagnostics` exactly.
pub fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len() + 8);
    out.push_str("file://");
    for &byte in text.as_bytes() {
        let kept = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
            );
        if kept {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// The name a log line and the status bar use for a server: the program's
/// file name, not the whole command line.
pub fn server_name(command: &[String]) -> String {
    command
        .first()
        .and_then(|program| Path::new(program).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "language server".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_uri_percent_encodes_spaces_and_non_ascii() {
        assert_eq!(
            file_uri(Path::new("/tmp/a b/c.rs")),
            "file:///tmp/a%20b/c.rs"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/café/你好.rs")),
            "file:///tmp/caf%C3%A9/%E4%BD%A0%E5%A5%BD.rs"
        );
        assert_eq!(file_uri(Path::new("/")), "file:///");
    }

    #[test]
    fn a_server_name_is_the_programs_file_name() {
        let command = vec!["/usr/bin/rust-analyzer".to_string()];
        assert_eq!(server_name(&command), "rust-analyzer");
        assert_eq!(
            server_name(&["basedpyright-langserver".to_string(), "--stdio".to_string()]),
            "basedpyright-langserver"
        );
        assert_eq!(server_name(&[]), "language server");
    }
}
