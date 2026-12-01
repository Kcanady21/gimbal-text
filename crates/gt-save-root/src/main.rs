// SPDX-License-Identifier: GPL-3.0-or-later
//! The root save helper, `gimbal-text-save-root`.
//!
//! The editor never runs as root. When a save needs it, the app asks polkit
//! and runs this helper through `pkexec`:
//!
//! ```text
//! gimbal-text-save-root read <path>    the file's bytes on stdout
//! gimbal-text-save-root write <path>   replace <path> with stdin's bytes
//! ```
//!
//! The helper is deliberately small: no GTK, no GIO, no `gt-core`, and
//! `#![forbid(unsafe_code)]`. Every message goes to stderr as
//! `[gimbal-text-save-root] …`; stdout carries only `read`'s bytes.
#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, chown};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

const LOG_PREFIX: &str = "[gimbal-text-save-root]";
/// The largest buffer this helper accepts or returns.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Folders a generated-system helper must never write or expose.
const PROTECTED: &[&str] = &["/nix/store", "/proc", "/sys", "/dev", "/run"];
/// The extended attributes that carry SELinux labels and POSIX ACLs.
const PRESERVED_XATTRS: &[&str] = &[
    "security.selinux",
    "system.posix_acl_access",
    "system.posix_acl_default",
];

const EXIT_USAGE: u8 = 2;
const EXIT_NOT_ABSOLUTE: u8 = 3;
const EXIT_FORBIDDEN: u8 = 4;
const EXIT_SYMLINK: u8 = 5;
const EXIT_NOT_REGULAR: u8 = 6;
const EXIT_TOO_LARGE: u8 = 7;
const EXIT_IO: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Usage,
    NotAbsolute,
    Forbidden,
    Symlink,
    NotRegular,
    TooLarge,
}

impl Refusal {
    fn code(self) -> u8 {
        match self {
            Self::Usage => EXIT_USAGE,
            Self::NotAbsolute => EXIT_NOT_ABSOLUTE,
            Self::Forbidden => EXIT_FORBIDDEN,
            Self::Symlink => EXIT_SYMLINK,
            Self::NotRegular => EXIT_NOT_REGULAR,
            Self::TooLarge => EXIT_TOO_LARGE,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Usage => "invalid arguments",
            Self::NotAbsolute => "the path must be absolute",
            Self::Forbidden => "the path is inside a protected directory",
            Self::Symlink => "the final component is a symlink",
            Self::NotRegular => "the path is not a regular file",
            Self::TooLarge => "the file is larger than 64 MiB",
        }
    }
}

#[derive(Debug)]
enum Failure {
    Refusal(Refusal),
    Io(io::Error),
}

impl Failure {
    fn code(&self) -> u8 {
        match self {
            Self::Refusal(refusal) => refusal.code(),
            Self::Io(_) => EXIT_IO,
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refusal(refusal)
    }
}

/// A validated target: its resolved folder plus the final component, which
/// is never followed.
#[derive(Debug)]
struct Target {
    path: PathBuf,
    metadata: Option<Metadata>,
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            report(&failure);
            ExitCode::from(failure.code())
        }
    }
}

fn run(args: &[OsString]) -> Result<(), Failure> {
    let (mode, path) = match args {
        [mode, path] => (mode.as_os_str(), Path::new(path)),
        _ => {
            return usage();
        }
    };
    if mode == OsStr::new("read") {
        let target = resolve(path)?;
        let bytes = read_file(&target)?;
        let mut stdout = io::stdout().lock();
        stdout.write_all(&bytes)?;
        stdout.flush()?;
        return Ok(());
    }
    if mode == OsStr::new("write") {
        let target = resolve(path)?;
        let bytes = read_stdin(MAX_BYTES)?;
        match &target.metadata {
            Some(metadata) => write_existing(&target, metadata, &bytes),
            None => write_new(&target, &bytes, 0, 0),
        }?;
        return Ok(());
    }
    usage()
}

fn usage() -> Result<(), Failure> {
    Err(Failure::Refusal(Refusal::Usage))
}

fn report(failure: &Failure) {
    match failure {
        Failure::Refusal(Refusal::Usage) => {
            eprintln!("{LOG_PREFIX} usage: gimbal-text-save-root <read|write> <absolute-path>")
        }
        Failure::Refusal(refusal) => eprintln!("{LOG_PREFIX} refusing: {}", refusal.message()),
        Failure::Io(error) => eprintln!("{LOG_PREFIX} {error}"),
    }
}

/// Check the path's shape and resolve its folder. The final component is
/// never resolved: saving through a symlink would write the link's target
/// with the link's permissions, so the helper refuses it.
fn resolve(path: &Path) -> Result<Target, Failure> {
    if !path.is_absolute() {
        return Err(Refusal::NotAbsolute.into());
    }
    // Refuse an obvious protected path before touching the filesystem; the
    // canonical folder below catches links and `..` that the kernel resolves.
    if forbidden(path) {
        return Err(Refusal::Forbidden.into());
    }
    let name = path.file_name().ok_or(Refusal::NotRegular)?;
    let parent = path.parent().ok_or(Refusal::NotAbsolute)?;
    let parent = fs::canonicalize(parent).map_err(|error| {
        Failure::Io(io::Error::new(
            error.kind(),
            format!("cannot resolve {}: {error}", parent.display()),
        ))
    })?;
    if forbidden(&parent) {
        return Err(Refusal::Forbidden.into());
    }
    // `parent` is already canonical; `name` is the final component and is
    // deliberately not resolved.
    let path = parent.join(name);
    if forbidden(&path) {
        return Err(Refusal::Forbidden.into());
    }
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(Refusal::Symlink.into());
            }
            if !metadata.is_file() {
                return Err(Refusal::NotRegular.into());
            }
            Some(metadata)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    Ok(Target { path, metadata })
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::RootDir | Component::Prefix(_) | Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

fn forbidden(path: &Path) -> bool {
    let path = normalize(path);
    PROTECTED
        .iter()
        .any(|prefix| path.starts_with(Path::new(prefix)))
}

fn read_file(target: &Target) -> Result<Vec<u8>, Failure> {
    let metadata = target.metadata.as_ref().ok_or_else(not_found)?;
    if metadata.len() > MAX_BYTES {
        return Err(Refusal::TooLarge.into());
    }
    let mut file = File::open(&target.path)?;
    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_BYTES) as usize);
    file.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Refusal::TooLarge.into());
    }
    Ok(bytes)
}

fn read_stdin(limit: u64) -> Result<Vec<u8>, Failure> {
    read_limited(io::stdin().lock(), limit)
}

/// Read at most `limit` bytes, refusing one more. Split from `read_stdin` so
/// tests can use an in-memory reader.
fn read_limited(mut reader: impl Read, limit: u64) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Refusal::TooLarge.into());
    }
    Ok(bytes)
}

/// Replace an existing file atomically: write a sibling temporary file, copy
/// the original's owner, mode and attributes, then rename over it.
fn write_existing(target: &Target, metadata: &Metadata, bytes: &[u8]) -> Result<(), Failure> {
    let parent = target.path.parent().ok_or(Refusal::NotAbsolute)?;
    let temporary = Temporary::create(parent)?;
    let result = (|| -> Result<(), Failure> {
        let mut file =
            temporary.file.borrow_mut().take().ok_or_else(|| {
                Failure::Io(io::Error::other("the temporary file is already closed"))
            })?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);

        // Owner first: changing it can clear set-id bits, so the mode goes on
        // afterwards.
        chown(&temporary.path, Some(metadata.uid()), Some(metadata.gid())).map_err(|error| {
            Failure::Io(io::Error::new(
                error.kind(),
                format!("cannot copy the owner and group: {error}"),
            ))
        })?;
        fs::set_permissions(
            &temporary.path,
            fs::Permissions::from_mode(metadata.mode() & 0o7777),
        )?;
        copy_attributes(&target.path, &temporary.path);
        Ok(())
    })();
    result?;
    fs::rename(&temporary.path, &target.path)?;
    temporary.keep();
    if let Err(error) = File::open(parent).and_then(|folder| folder.sync_all()) {
        warn(format_args!(
            "the file is saved but the folder sync failed: {error}"
        ));
    }
    Ok(())
}

/// Create a new file as `owner`, mode 0644. A folder's default ACLs are left
/// to the kernel (they apply on creation); otherwise the mode is set
/// explicitly so the process umask cannot narrow it.
fn write_new(target: &Target, bytes: &[u8], uid: u32, gid: u32) -> Result<(), Failure> {
    let parent = target.path.parent().ok_or(Refusal::NotAbsolute)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o644);
    let mut file = options.open(&target.path)?;
    let result = (|| -> Result<(), Failure> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        chown(&target.path, Some(uid), Some(gid))?;
        if !has_default_acl(parent) {
            fs::set_permissions(&target.path, fs::Permissions::from_mode(0o644))?;
        }
        if let Err(error) = File::open(parent).and_then(|folder| folder.sync_all()) {
            warn(format_args!(
                "the file is saved but the folder sync failed: {error}"
            ));
        }
        Ok(())
    })();
    if result.is_err() {
        // Do not leave a half-created file behind when, for example, the
        // owner cannot be set.
        let _ = fs::remove_file(&target.path);
    }
    result
}

fn has_default_acl(folder: &Path) -> bool {
    match xattr::get(folder, "system.posix_acl_default") {
        Ok(value) => value.is_some(),
        Err(_) => false,
    }
}

/// Copy the original's extended attributes (SELinux labels, ACLs and anything
/// else present). A default ACL on the folder would otherwise add an ACL the
/// original never had, so the three metadata attributes are removed when the
/// original lacks them. Failures are logged, not fatal: some filesystems and
/// test environments do not support the attribute.
fn copy_attributes(from: &Path, to: &Path) {
    let names: Vec<OsString> = match xattr::list(from) {
        Ok(names) => names.collect(),
        Err(error) => {
            warn(format_args!("cannot list extended attributes: {error}"));
            return;
        }
    };
    for name in &names {
        match xattr::get(from, name) {
            Ok(Some(value)) => {
                if let Err(error) = xattr::set(to, name, &value) {
                    warn(format_args!(
                        "cannot copy {}: {error}",
                        name.to_string_lossy()
                    ));
                }
            }
            Ok(None) => {}
            Err(error) => warn(format_args!(
                "cannot read {}: {error}",
                name.to_string_lossy()
            )),
        }
    }
    for name in PRESERVED_XATTRS {
        let key = OsStr::new(name);
        if !names.iter().any(|present| present == key) {
            // A default ACL on the folder gave the temporary file an
            // attribute the original never had; do not carry it over.
            let _ = xattr::remove(to, key);
        }
    }
}

fn not_found() -> Failure {
    Failure::Io(io::Error::new(
        io::ErrorKind::NotFound,
        "the file does not exist",
    ))
}

fn warn(message: std::fmt::Arguments<'_>) {
    eprintln!("{LOG_PREFIX} {message}");
}

/// The sibling temp file, removed on drop unless [`Temporary::keep`] says the
/// rename happened.
struct Temporary {
    path: PathBuf,
    file: std::cell::RefCell<Option<File>>,
    keep: std::cell::Cell<bool>,
}

impl Temporary {
    fn create(parent: &Path) -> Result<Self, Failure> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        for attempt in 0..100 {
            let path = parent.join(format!(
                ".gimbal-text-save-root.{}.{stamp}.{attempt}.tmp",
                std::process::id()
            ));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            match options.open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: std::cell::RefCell::new(Some(file)),
                        keep: std::cell::Cell::new(false),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(Failure::Io(io::Error::other(
            "cannot create a temporary file in the folder",
        )))
    }

    fn keep(&self) {
        self.keep.set(true);
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.keep.get() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Scratch {
        path: PathBuf,
    }

    impl Scratch {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "gimbal-text-save-root-{label}-{}-{stamp}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn refusal(error: Failure) -> Refusal {
        match error {
            Failure::Refusal(refusal) => refusal,
            Failure::Io(error) => panic!("expected a refusal, got {error}"),
        }
    }

    fn current_id(path: &Path) -> (u32, u32) {
        let metadata = fs::metadata(path).unwrap();
        (metadata.uid(), metadata.gid())
    }

    #[test]
    fn a_relative_path_is_refused() {
        assert_eq!(
            refusal(resolve(Path::new("etc/hosts")).unwrap_err()),
            Refusal::NotAbsolute
        );
        assert_eq!(
            refusal(resolve(Path::new("/")).unwrap_err()),
            Refusal::NotRegular
        );
    }

    #[test]
    fn every_protected_folder_is_refused() {
        for path in [
            "/nix/store/x",
            "/proc/self/environ",
            "/sys/kernel",
            "/dev/null",
            "/run/user/1000/x",
            "/etc/../proc/version",
        ] {
            assert_eq!(
                refusal(resolve(Path::new(path)).unwrap_err()),
                Refusal::Forbidden,
                "{path}"
            );
        }
    }

    #[test]
    fn a_symlinked_final_component_is_refused() {
        let scratch = Scratch::new("symlink");
        let file = scratch.path.join("file");
        let link = scratch.path.join("link");
        fs::write(&file, "x").unwrap();
        symlink(&file, &link).unwrap();
        assert_eq!(refusal(resolve(&link).unwrap_err()), Refusal::Symlink);
    }

    #[test]
    fn a_non_regular_file_is_refused() {
        let scratch = Scratch::new("folder");
        let folder = scratch.path.join("folder");
        fs::create_dir(&folder).unwrap();
        assert_eq!(refusal(resolve(&folder).unwrap_err()), Refusal::NotRegular);
    }

    #[test]
    fn an_oversized_read_is_refused() {
        let scratch = Scratch::new("large-read");
        let file = scratch.path.join("large");
        File::create(&file).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let target = resolve(&file).unwrap();
        assert_eq!(refusal(read_file(&target).unwrap_err()), Refusal::TooLarge);
    }

    #[test]
    fn an_oversized_write_is_refused() {
        let input = io::repeat(b'x').take(65);
        assert_eq!(
            refusal(read_limited(input, 64).expect_err("too large")),
            Refusal::TooLarge
        );
        // The boundary itself is accepted.
        let exact = io::repeat(b'x').take(64);
        assert_eq!(read_limited(exact, 64).unwrap().len(), 64);
    }

    #[test]
    fn reading_returns_exactly_the_files_bytes() {
        let scratch = Scratch::new("read");
        let file = scratch.path.join("file");
        fs::write(&file, b"one\ntwo\n").unwrap();
        let target = resolve(&file).unwrap();
        assert_eq!(read_file(&target).unwrap(), b"one\ntwo\n");
    }

    #[test]
    fn writing_an_existing_file_keeps_its_mode_and_owner() {
        let scratch = Scratch::new("write-existing");
        let file = scratch.path.join("file");
        fs::write(&file, b"old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let xattr_supported = xattr::set(&file, "user.gimbal-test", b"one").is_ok();
        let (uid, gid) = current_id(&file);
        let target = resolve(&file).unwrap();
        let metadata = target.metadata.as_ref().unwrap();
        write_existing(&target, metadata, b"new\n").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new\n");
        let after = fs::metadata(&file).unwrap();
        assert_eq!(after.mode() & 0o7777, 0o640);
        assert_eq!((after.uid(), after.gid()), (uid, gid));
        if xattr_supported {
            assert_eq!(
                xattr::get(&file, "user.gimbal-test").unwrap(),
                Some(b"one".to_vec())
            );
        }
        let leftovers: Vec<_> = fs::read_dir(&scratch.path)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("gimbal-text-save-root")
            })
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn writing_a_new_file_creates_a_regular_file_with_the_bytes() {
        let scratch = Scratch::new("write-new");
        let file = scratch.path.join("new.txt");
        let target = resolve(&file).unwrap();
        let (uid, gid) = current_id(&scratch.path);
        write_new(&target, b"hello\n", uid, gid).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"hello\n");
        let metadata = fs::metadata(&file).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.mode() & 0o777, 0o644);
        assert_eq!((metadata.uid(), metadata.gid()), (uid, gid));
    }

    #[test]
    fn an_existing_target_is_not_treated_as_new() {
        let scratch = Scratch::new("exists");
        let file = scratch.path.join("file");
        fs::write(&file, "old").unwrap();
        let target = resolve(&file).unwrap();
        assert!(target.metadata.is_some());
        assert_eq!(target.path, file);
    }

    #[test]
    fn usage_needs_exactly_two_arguments() {
        let error = run(&[]).unwrap_err();
        assert_eq!(error.code(), EXIT_USAGE);
        let error = run(&[OsString::from("read")]).unwrap_err();
        assert_eq!(error.code(), EXIT_USAGE);
        let error = run(&[
            OsString::from("read"),
            OsString::from("/tmp/x"),
            OsString::from("extra"),
        ])
        .unwrap_err();
        assert_eq!(error.code(), EXIT_USAGE);
    }

    #[test]
    fn the_largest_read_below_the_limit_is_accepted() {
        let scratch = Scratch::new("limit");
        let file = scratch.path.join("exact");
        File::create(&file).unwrap().set_len(MAX_BYTES).unwrap();
        let target = resolve(&file).unwrap();
        // Reading the whole file is fine; only `+ 1` is refused.
        assert_eq!(read_file(&target).unwrap().len() as u64, MAX_BYTES);
    }
}
