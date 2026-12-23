// SPDX-License-Identifier: GPL-3.0-or-later
//! Crash recovery: unsaved buffers written beside a small TOML sidecar.
//!
//! The store is plain files under `$XDG_STATE_HOME/gimbal-text/recovery`:
//! `<id>.txt` holds the buffer text and `<id>.toml` holds the original path,
//! encoding, newline, cursor and save time. Nothing here touches GTK, so the
//! write/scan/delete behaviour is unit-tested.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use toml_edit::{DocumentMut, Item};

/// What the sidecar remembers about a buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// The file the buffer belongs to, if any.
    pub path: Option<PathBuf>,
    /// The GLib charset name, if the buffer was loaded from a file.
    pub encoding: Option<String>,
    /// `lf`, `crlf` or `cr`.
    pub newline: Option<String>,
    /// Whether the buffer displays an implicit trailing newline that is not
    /// part of its text.
    pub implicit_trailing_newline: Option<bool>,
    /// The cursor line, zero-based.
    pub cursor_line: i64,
    /// The cursor column, zero-based.
    pub cursor_column: i64,
    /// Unix seconds when the snapshot was written.
    pub saved_at: u64,
    /// The version of the file these edits were made to, so that a save
    /// after the recovery can tell that another program changed it since.
    pub disk: Option<OnDisk>,
}

/// One version of a file on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnDisk {
    /// Its modification time, in nanoseconds since 1970.
    pub modified_ns: i64,
    pub size: i64,
}

/// One recovered buffer: its id, text and sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovered {
    pub id: String,
    pub text: String,
    pub meta: Meta,
}

/// The recovery folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `$XDG_STATE_HOME/gimbal-text/recovery`, or under `$HOME/.local/state`.
    pub fn default_store() -> Option<Self> {
        default_dir().map(Self::new)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Write one snapshot. The text and the sidecar are each written through
    /// a temporary file and renamed, so a crash mid-write cannot leave a
    /// half-snapshot that the scanner mistakes for a complete one.
    pub fn save(&self, id: &str, text: &str, meta: &Meta) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        write_atomic(&self.dir.join(format!("{id}.txt")), text.as_bytes())?;
        write_atomic(
            &self.dir.join(format!("{id}.toml")),
            sidecar(meta).as_bytes(),
        )
    }

    /// Delete both files for `id`. A missing snapshot is not an error: a save
    /// and a discard can race the debounce.
    pub fn remove(&self, id: &str) {
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.txt")));
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.toml")));
    }

    /// Every complete snapshot, oldest first. A `.txt` without a sidecar is
    /// still recovered with default metadata; a sidecar without text is
    /// ignored.
    pub fn scan(&self) -> Vec<Recovered> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut recovered = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("txt") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let meta = std::fs::read_to_string(self.dir.join(format!("{id}.toml")))
                .ok()
                .and_then(|text| parse_sidecar(&text))
                .unwrap_or_default();
            recovered.push(Recovered {
                id: id.to_string(),
                text,
                meta,
            });
        }
        recovered.sort_by(|left, right| {
            left.meta
                .saved_at
                .cmp(&right.meta.saved_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        recovered
    }
}

/// A unique id for one buffer. The timestamp keeps ids from different runs
/// apart; the counter keeps two buffers created in the same nanosecond apart.
pub fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{counter:x}")
}

/// Unix seconds, for [`Meta::saved_at`].
pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// `$XDG_STATE_HOME/gimbal-text/recovery`, or under `$HOME/.local/state`.
pub fn default_dir() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(state_home).join("gimbal-text/recovery"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".local/state/gimbal-text/recovery"))
}

fn sidecar(meta: &Meta) -> String {
    let mut document = DocumentMut::new();
    if let Some(path) = &meta.path {
        document["path"] = toml_edit::value(path.to_string_lossy().into_owned());
    }
    if let Some(encoding) = &meta.encoding {
        document["encoding"] = toml_edit::value(encoding.clone());
    }
    if let Some(newline) = &meta.newline {
        document["newline"] = toml_edit::value(newline.clone());
    }
    if let Some(implicit) = meta.implicit_trailing_newline {
        document["implicit_trailing_newline"] = toml_edit::value(implicit);
    }
    document["cursor_line"] = toml_edit::value(meta.cursor_line);
    document["cursor_column"] = toml_edit::value(meta.cursor_column);
    document["saved_at"] = toml_edit::value(i64::try_from(meta.saved_at).unwrap_or(i64::MAX));
    if let Some(disk) = meta.disk {
        document["disk_modified_ns"] = toml_edit::value(disk.modified_ns);
        document["disk_size"] = toml_edit::value(disk.size);
    }
    document.to_string()
}

fn parse_sidecar(text: &str) -> Option<Meta> {
    let document: DocumentMut = text.parse().ok()?;
    let string = |key: &str| {
        document
            .as_table()
            .get(key)
            .and_then(Item::as_str)
            .map(str::to_string)
    };
    let integer = |key: &str| document.as_table().get(key).and_then(Item::as_integer);
    let number = |key: &str| integer(key).unwrap_or(0);
    let boolean = |key: &str| document.as_table().get(key).and_then(Item::as_bool);
    Some(Meta {
        path: string("path").map(PathBuf::from),
        encoding: string("encoding"),
        newline: string("newline"),
        implicit_trailing_newline: boolean("implicit_trailing_newline"),
        cursor_line: number("cursor_line").max(0),
        cursor_column: number("cursor_column").max(0),
        saved_at: u64::try_from(number("saved_at")).unwrap_or(0),
        disk: integer("disk_modified_ns")
            .zip(integer("disk_size"))
            .map(|(modified_ns, size)| OnDisk { modified_ns, size }),
    })
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(label: &str) -> Store {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-recovery-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Store::new(dir)
    }

    fn meta(path: &str, line: i64, column: i64) -> Meta {
        Meta {
            path: Some(PathBuf::from(path)),
            encoding: Some("UTF-8".to_string()),
            newline: Some("crlf".to_string()),
            implicit_trailing_newline: Some(false),
            cursor_line: line,
            cursor_column: column,
            saved_at: 1_700_000_000,
            disk: Some(OnDisk {
                modified_ns: 1_797_989_507_438_229_712,
                size: 4096,
            }),
        }
    }

    #[test]
    fn a_snapshot_survives_a_scan_with_its_sidecar() {
        let store = temp_store("round-trip");
        let meta = meta("/tmp/a \"quoted\" folder/notes.md", 12, 4);
        store
            .save("one", "first line\nsecond line\n", &meta)
            .unwrap();
        let recovered = store.scan();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id, "one");
        assert_eq!(recovered[0].text, "first line\nsecond line\n");
        assert_eq!(recovered[0].meta, meta);
        assert!(!store.dir().join("one.txt.tmp").exists());
        assert!(!store.dir().join("one.toml.tmp").exists());
        store.remove("one");
        assert!(store.scan().is_empty());
        assert!(!store.dir().join("one.txt").exists());
        assert!(!store.dir().join("one.toml").exists());
        std::fs::remove_dir_all(store.dir()).unwrap();
    }

    #[test]
    fn an_untitled_snapshot_needs_no_path() {
        let store = temp_store("untitled");
        let meta = Meta {
            saved_at: 42,
            ..Meta::default()
        };
        store.save("untitled", "hello", &meta).unwrap();
        let recovered = store.scan();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].meta.path, None);
        assert_eq!(recovered[0].meta.saved_at, 42);
        store.remove("untitled");
        std::fs::remove_dir_all(store.dir()).unwrap();
    }

    #[test]
    fn text_without_a_sidecar_is_still_recovered_with_defaults() {
        let store = temp_store("no-sidecar");
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.dir().join("orphan.txt"), "kept").unwrap();
        let recovered = store.scan();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].text, "kept");
        assert_eq!(recovered[0].meta, Meta::default());
        std::fs::remove_dir_all(store.dir()).unwrap();
    }

    #[test]
    fn a_broken_sidecar_does_not_lose_the_text() {
        let store = temp_store("broken-sidecar");
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.dir().join("one.txt"), "kept").unwrap();
        std::fs::write(store.dir().join("one.toml"), "path = [").unwrap();
        let recovered = store.scan();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].text, "kept");
        assert_eq!(recovered[0].meta, Meta::default());
        std::fs::remove_dir_all(store.dir()).unwrap();
    }

    #[test]
    fn the_sidecar_is_not_a_recovered_buffer() {
        let store = temp_store("only-sidecar");
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.dir().join("gone.toml"), "path = \"/tmp/x\"\n").unwrap();
        assert!(store.scan().is_empty());
        std::fs::remove_dir_all(store.dir()).unwrap();
    }

    #[test]
    fn snapshots_scan_oldest_first() {
        let store = temp_store("order");
        let mut older = meta("/tmp/older", 0, 0);
        older.saved_at = 10;
        let mut newer = meta("/tmp/newer", 0, 0);
        newer.saved_at = 20;
        store.save("b", "newer", &newer).unwrap();
        store.save("a", "older", &older).unwrap();
        let recovered = store.scan();
        assert_eq!(recovered[0].id, "a");
        assert_eq!(recovered[1].id, "b");
        std::fs::remove_dir_all(store.dir()).unwrap();
    }

    #[test]
    fn ids_are_unique() {
        let first = new_id();
        let second = new_id();
        assert_ne!(first, second);
        assert!(!first.is_empty());
    }

    #[test]
    fn the_default_folder_follows_the_state_home() {
        let path = default_dir().expect("a state folder");
        assert!(path.ends_with("gimbal-text/recovery"), "{path:?}");
    }
}
