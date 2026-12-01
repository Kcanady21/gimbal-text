// SPDX-License-Identifier: GPL-3.0-or-later
//! The JSON-RPC transport's only unusual part: `Content-Length` framing.
//!
//! The protocol is one header block, a blank line, then exactly that many
//! UTF-8 bytes of JSON. No async runtime is involved: the reader thread blocks
//! on stdin and the writer thread on a channel.

use std::io::{self, BufRead, Write};

/// The largest message we accept. A runaway server must not make the app
/// allocate without bound; 64 MiB is far above any real initialize result.
pub const MAX_CONTENT_LENGTH: usize = 64 * 1024 * 1024;

/// One JSON message with its `Content-Length` header.
pub fn encode(message: &str) -> Vec<u8> {
    let mut bytes = format!("Content-Length: {}\r\n\r\n", message.len()).into_bytes();
    bytes.extend_from_slice(message.as_bytes());
    bytes
}

/// Write one framed message.
pub fn write_message(writer: &mut impl Write, message: &str) -> io::Result<()> {
    writer.write_all(&encode(message))?;
    writer.flush()
}

/// Read one message. `Ok(None)` is a clean end of stream before a header byte;
/// anything else is a protocol or I/O error.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut content_length = None;
    let mut saw_header = false;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            if saw_header {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the server closed inside a header block",
                ));
            }
            return Ok(None);
        }
        saw_header = true;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("not a header line: {line:?}"),
            ));
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim();
            let length: usize = value.parse().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("bad Content-Length: {value:?}"),
                )
            })?;
            if length > MAX_CONTENT_LENGTH {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Content-Length {length} is over the cap"),
                ));
            }
            content_length = Some(length);
        }
    }
    let Some(length) = content_length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a message without Content-Length",
        ));
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn one_message_round_trips() {
        let text = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}";
        let framed = encode(text);
        assert_eq!(
            &framed[..format!("Content-Length: {}\r\n\r\n", text.len()).len()],
            format!("Content-Length: {}\r\n\r\n", text.len()).as_bytes()
        );
        let mut cursor = Cursor::new(framed);
        assert_eq!(read_message(&mut cursor).unwrap().as_deref(), Some(text));
        assert_eq!(read_message(&mut cursor).unwrap(), None);
    }

    #[test]
    fn several_messages_are_read_in_order() {
        let mut bytes = encode("{\"a\":1}");
        bytes.extend(encode("{\"b\":2}"));
        let mut cursor = Cursor::new(bytes);
        assert_eq!(
            read_message(&mut cursor).unwrap().as_deref(),
            Some("{\"a\":1}")
        );
        assert_eq!(
            read_message(&mut cursor).unwrap().as_deref(),
            Some("{\"b\":2}")
        );
        assert_eq!(read_message(&mut cursor).unwrap(), None);
    }

    #[test]
    fn the_header_name_is_case_insensitive_and_other_headers_are_ignored() {
        let body = "{\"x\":true}";
        let framed = format!(
            "content-length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{body}",
            body.len()
        );
        let mut cursor = Cursor::new(framed.into_bytes());
        assert_eq!(read_message(&mut cursor).unwrap().as_deref(), Some(body));
    }

    #[test]
    fn a_multibyte_body_is_counted_in_bytes() {
        let body = "{\"message\":\"café 你好\"}";
        let mut cursor = Cursor::new(encode(body));
        assert_eq!(read_message(&mut cursor).unwrap().as_deref(), Some(body));
    }

    #[test]
    fn a_missing_length_or_a_short_body_is_an_error() {
        let mut cursor = Cursor::new(b"\r\n{}".to_vec());
        assert!(read_message(&mut cursor).is_err());

        let mut cursor = Cursor::new(b"Content-Length: 20\r\n\r\n{}".to_vec());
        assert!(read_message(&mut cursor).is_err());
    }

    #[test]
    fn the_cap_refuses_a_huge_message_before_allocating() {
        let mut cursor =
            Cursor::new(format!("Content-Length: {}\r\n\r\n", MAX_CONTENT_LENGTH + 1).into_bytes());
        assert!(read_message(&mut cursor).is_err());
    }
}
