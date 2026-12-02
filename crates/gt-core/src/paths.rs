// SPDX-License-Identifier: GPL-3.0-or-later
//! Path rules: generated files, administrator saves and `admin://` URIs.
//!
//! These are the decisions the UI makes before it opens or saves a file. The
//! checks themselves are here, not in the widget code, so they can be tested
//! without GTK. `gt-save-root` repeats the protected-directory rule on purpose:
//! the helper is a small, root-run binary and must not drag in the rest of
//! `gt-core` (and its TOML/editorconfig dependencies).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{Access, access};

/// Directories containing NixOS-generated files.
pub const NIX_STORE: &str = "/nix/store";
const NIX_STATIC: &str = "/etc/static";

/// The path the `.deb` installs the root-save helper at, and the path the
/// shipped polkit action binds through `org.freedesktop.policykit.exec.path`.
pub const SAVE_ROOT_DEFAULT: &str = "/usr/libexec/gimbal-text-save-root";

/// Where this build looks for the installed root-save helper.
///
/// A Nix build sets `GIMBAL_TEXT_SAVE_ROOT_PATH` to the helper's store path
/// (`flake.nix`); every other build uses [`SAVE_ROOT_DEFAULT`]. `gt-ui` reads
/// this value, never the environment, so a release build cannot be pointed at
/// a user-writable helper.
pub const SAVE_ROOT_PATH: &str = match option_env!("GIMBAL_TEXT_SAVE_ROOT_PATH") {
    Some(path) => path,
    None => SAVE_ROOT_DEFAULT,
};

/// Gimbal OS keeps the user's Nix configuration here. When it exists, the
/// generated-file banner points at it.
pub const GIMBAL_CONFIG: &str = "/etc/gimbal";

/// Whether the path goes through the Nix store or the static /etc tree,
/// directly or through a symlink.
pub fn is_generated(path: &Path) -> bool {
    generated_in(path, &[Path::new(NIX_STORE), Path::new(NIX_STATIC)])
}

/// The same rule with an explicit store prefix, for tests with a fake store
/// under `/tmp`.
pub fn is_generated_in(path: &Path, store: &Path) -> bool {
    generated_in(path, &[store])
}

fn generated_in(path: &Path, roots: &[&Path]) -> bool {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => return false,
        }
    };
    walk_links(&absolute, roots)
}

/// Follow the path one component at a time, including up to 40 symlinks.
fn walk_links(path: &Path, roots: &[&Path]) -> bool {
    let roots: Vec<_> = roots.iter().map(|root| normalize(root)).collect();
    let protected = |path: &Path| {
        let path = normalize(path);
        roots.iter().any(|root| path.starts_with(root))
    };
    let mut base = PathBuf::from("/");
    let mut queue = steps(path);
    let mut hops = 0;
    while let Some(step) = queue.pop_front() {
        match step {
            Step::Parent => {
                base.pop();
                if protected(&base) {
                    return true;
                }
            }
            Step::Name(name) => {
                base.push(&name);
                if protected(&base) {
                    return true;
                }
                let Ok(metadata) = fs::symlink_metadata(&base) else {
                    continue;
                };
                if !metadata.file_type().is_symlink() {
                    continue;
                }
                hops += 1;
                if hops > 40 {
                    return false;
                }
                let Ok(target) = fs::read_link(&base) else {
                    continue;
                };
                let target = if target.is_absolute() {
                    target
                } else {
                    base.parent().unwrap_or(Path::new("/")).join(target)
                };
                if protected(&target) {
                    return true;
                }
                // Walk the link target itself, then continue with whatever
                // followed the link in the original path.
                let mut next = steps(&target);
                next.extend(queue);
                queue = next;
                base = PathBuf::from("/");
            }
        }
    }
    false
}

enum Step {
    Parent,
    Name(OsString),
}

fn steps(path: &Path) -> VecDeque<Step> {
    path.components()
        .filter_map(|component| match component {
            Component::ParentDir => Some(Step::Parent),
            Component::Normal(name) => Some(Step::Name(name.to_os_string())),
            Component::RootDir | Component::Prefix(_) | Component::CurDir => None,
        })
        .collect()
}

/// Resolve `.` and `..` without touching the filesystem (symlinks are handled
/// by the caller). Always produces an absolute path.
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

/// Whether saving `path` needs the administrator helper.
///
/// An existing file is judged by `access(2)` write permission, so ACLs and
/// supplementary groups count; ownership alone does not. A new file is judged
/// by whether this user may create entries in its folder.
pub fn needs_admin(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => !can_write(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            path.parent().is_none_or(|parent| !can_write_folder(parent))
        }
        Err(_) => true,
    }
}

/// Whether the real user may write `path` (contents, not its folder).
pub fn can_write(path: &Path) -> bool {
    access(path, Access::WRITE_OK).is_ok()
}

/// Whether the real user may read `path`.
pub fn can_read(path: &Path) -> bool {
    access(path, Access::READ_OK).is_ok()
}

/// Whether the real user may create files in `folder`: it needs write and
/// search permission on the directory.
pub fn can_write_folder(folder: &Path) -> bool {
    access(folder, Access::WRITE_OK | Access::EXEC_OK).is_ok()
}

/// Turn a GIO `admin://` URI into the plain path it names.
///
/// Gimbal Files' "Open as Administrator" sends `admin://` + the percent-
/// encoded path from `file://` (so `admin:///etc/x`). The host form
/// `admin://localhost/etc/x` is accepted too. Invalid escapes and relative
/// results are refused.
pub fn admin_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("admin://")?;
    let encoded = if let Some(rest) = rest.strip_prefix("localhost/") {
        format!("/{rest}")
    } else if rest.starts_with('/') {
        rest.to_string()
    } else {
        return None;
    };
    let bytes = percent_decode(encoded.as_bytes())?;
    if bytes.first() != Some(&b'/') {
        return None;
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

fn percent_decode(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_digit(*bytes.get(index + 1)?)?;
            let low = hex_digit(*bytes.get(index + 2)?)?;
            out.push(high << 4 | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The generated-file banner. Gimbal OS adds the configuration folder when it
/// exists.
pub fn generated_message(has_gimbal_config: bool) -> String {
    let mut message = String::from(
        "This file is generated by NixOS and can't be edited here. \
         Change it in your Nix configuration.",
    );
    if has_gimbal_config {
        message.push_str(" (in `/etc/gimbal`)");
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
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
                "gimbal-text-paths-{label}-{}-{stamp}",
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

    fn current_uid() -> u32 {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(std::env::temp_dir()).unwrap().uid()
    }

    #[test]
    fn the_static_etc_tree_is_read_only_even_before_resolving_symlinks() {
        assert!(is_generated(Path::new("/etc/static/generated.nix")));
        assert!(!is_generated(Path::new(
            "/etc/static-other/configuration.nix"
        )));
    }

    #[test]
    fn a_store_path_is_generated() {
        let scratch = Scratch::new("store");
        let store = scratch.path.join("store");
        fs::create_dir_all(store.join("abc")).unwrap();
        let file = store.join("abc/source.nix");
        fs::write(&file, "x").unwrap();
        assert!(is_generated_in(&file, &store));
        assert!(is_generated_in(&store, &store));
        assert!(!is_generated_in(&scratch.path, &store));
    }

    #[test]
    fn a_chain_of_links_into_the_store_is_generated() {
        let scratch = Scratch::new("links");
        let store = scratch.path.join("store");
        fs::create_dir_all(store.join("abc")).unwrap();
        let target = store.join("abc/source.nix");
        fs::write(&target, "x").unwrap();
        let first = scratch.path.join("first");
        let second = scratch.path.join("second");
        let outside = scratch.path.join("outside");
        symlink(&target, &first).unwrap();
        symlink(&first, &second).unwrap();
        symlink(&scratch.path, &outside).unwrap();
        assert!(is_generated_in(&first, &store));
        assert!(is_generated_in(&second, &store));
        assert!(!is_generated_in(&outside, &store));
    }

    #[test]
    fn a_link_that_only_passes_through_the_store_is_generated() {
        let scratch = Scratch::new("through");
        let store = scratch.path.join("store");
        fs::create_dir_all(&store).unwrap();
        let link = scratch.path.join("link");
        symlink(&store, &link).unwrap();
        // `link/..` leaves the store again; the link itself was inside it.
        assert!(is_generated_in(&link.join(".."), &store));
        assert!(is_generated_in(&link.join("nixpkgs"), &store));
    }

    #[test]
    fn a_missing_path_is_not_generated() {
        let scratch = Scratch::new("missing");
        assert!(!is_generated_in(
            &scratch.path.join("not-there"),
            &scratch.path.join("store")
        ));
    }

    #[test]
    fn needs_admin_checks_access_not_ownership() {
        if current_uid() == 0 {
            // root passes every access check; the assertions below cannot run.
            return;
        }
        let scratch = Scratch::new("admin");
        let file = scratch.path.join("owned");
        fs::write(&file, "x").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!needs_admin(&file));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(needs_admin(&file));

        let folder = scratch.path.join("closed");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(needs_admin(&folder.join("new.txt")));
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!needs_admin(&folder.join("new.txt")));
    }

    #[test]
    fn readability_is_checked_not_guessed_from_the_owner() {
        if current_uid() == 0 {
            return;
        }
        let scratch = Scratch::new("readable");
        let file = scratch.path.join("file");
        fs::write(&file, "x").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(!can_read(&file));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(can_read(&file));
    }

    #[test]
    fn admin_uris_become_plain_paths() {
        assert_eq!(admin_path("admin:///etc/x"), Some(PathBuf::from("/etc/x")));
        assert_eq!(
            admin_path("admin:///tmp/a%20b%23%25()z"),
            Some(PathBuf::from("/tmp/a b#%()z"))
        );
        assert_eq!(
            admin_path("admin://localhost/etc/x"),
            Some(PathBuf::from("/etc/x"))
        );
        assert_eq!(admin_path("admin://relative/x"), None);
        assert_eq!(admin_path("file:///etc/x"), None);
        assert_eq!(admin_path("admin:///bad%2"), None);
    }

    #[test]
    fn admin_uri_bytes_need_not_be_utf8() {
        let path = admin_path("admin:///tmp/nonutf8-%FF.txt").expect("a path");
        assert_eq!(
            path.as_os_str().as_encoded_bytes(),
            b"/tmp/nonutf8-\xff.txt"
        );
    }

    #[test]
    fn the_shipped_policy_binds_the_default_helper_path() {
        const POLICY: &str =
            include_str!("../../../packaging/io.github.kcanady21.GimbalText.policy");
        let marker = "<annotate key=\"org.freedesktop.policykit.exec.path\">";
        let start = POLICY.find(marker).expect("the policy has an exec.path") + marker.len();
        let end = start
            + POLICY[start..]
                .find("</annotate>")
                .expect("the exec.path annotation is closed");
        assert_eq!(&POLICY[start..end], SAVE_ROOT_DEFAULT);
        if option_env!("GIMBAL_TEXT_SAVE_ROOT_PATH").is_none() {
            assert_eq!(SAVE_ROOT_PATH, SAVE_ROOT_DEFAULT);
        }
    }

    #[test]
    fn the_generated_message_names_the_nix_configuration() {
        let plain = generated_message(false);
        assert!(plain.contains("generated by NixOS"));
        assert!(plain.contains("Nix configuration"));
        assert!(!plain.contains("/etc/gimbal"));
        let gimbal = generated_message(true);
        assert!(gimbal.contains("(in `/etc/gimbal`)"));
    }
}
