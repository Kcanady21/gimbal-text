// SPDX-License-Identifier: GPL-3.0-or-later
//! Running `gimbal-text-save-root` through `pkexec`.
//!
//! The app never runs as root. Polkit prompts, `pkexec` starts the helper as
//! root, and this module moves the bytes: `read` comes back on stdout, `write`
//! goes in on stdin. The call is asynchronous so the window stays responsive
//! while the password dialog is up.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use gtk::gio;
use gtk::glib;

const PKEXEC: &str = "pkexec";
const LOG_PREFIX: &str = "[gimbal-text-save-root]";
/// Shown instead of starting `pkexec` when the installed helper is absent.
pub const HELPER_MISSING: &str = "The administrator helper isn't installed.";

/// One finished helper run. A non-zero status is still a `Result::Ok` here;
/// [`Output::into_success`] turns it into the message the window shows.
pub struct Output {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Output {
    pub fn into_success(self) -> Result<Vec<u8>, String> {
        if self.status == 0 {
            Ok(self.stdout)
        } else {
            Err(failure_message(self.status, &self.stderr))
        }
    }
}

/// Where the helper is. In a release build this is only the installed path
/// that the policy binds to (`SAVE_ROOT_PATH`; M1f makes it a build-time
/// setting). A development build may also use `GIMBAL_TEXT_SAVE_ROOT` or the
/// helper next to `gimbal-text` in `target/…`.
///
/// A helper next to a user-writable binary must never be `pkexec`ed in a
/// release build: any program running as the user could replace it, and
/// `pkexec` would run it as root under its generic prompt.
pub fn helper_path() -> PathBuf {
    let installed = PathBuf::from(gt_core::paths::SAVE_ROOT_PATH);
    #[cfg(debug_assertions)]
    let env_override = std::env::var_os("GIMBAL_TEXT_SAVE_ROOT").map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    let env_override = None;
    #[cfg(debug_assertions)]
    let next_to_binary = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()
            .map(|folder| folder.join(gt_core::SAVE_ROOT_BINARY))
    });
    #[cfg(not(debug_assertions))]
    let next_to_binary = None;
    choose_helper(
        installed.clone(),
        installed.is_file(),
        next_to_binary,
        env_override,
        cfg!(debug_assertions),
    )
}

/// The pure part of [`helper_path`], testable for both build kinds. A release
/// build ignores the environment and the binary folder entirely.
fn choose_helper(
    installed: PathBuf,
    installed_exists: bool,
    next_to_binary: Option<PathBuf>,
    env_override: Option<PathBuf>,
    debug: bool,
) -> PathBuf {
    if !debug {
        return installed;
    }
    if let Some(path) = env_override {
        return path;
    }
    if installed_exists {
        return installed;
    }
    next_to_binary.unwrap_or(installed)
}

/// The exact `pkexec` command line, for tests.
#[cfg(test)]
pub fn command(mode: &str, path: &Path) -> Vec<OsString> {
    command_with(&helper_path(), mode, path)
}

fn command_with(helper: &Path, mode: &str, path: &Path) -> Vec<OsString> {
    vec![
        OsString::from(PKEXEC),
        helper.as_os_str().to_os_string(),
        OsString::from(mode),
        path.as_os_str().to_os_string(),
    ]
}

/// Run `read` or `write` and call `done` on the main loop.
pub fn run(
    mode: &str,
    path: &Path,
    input: Option<Vec<u8>>,
    done: impl FnOnce(Result<Output, String>) + 'static,
) {
    let helper = helper_path();
    if !helper.is_file() {
        // In a release build this is the only path; never fall back to a
        // user-writable file next to the binary, and never call pkexec.
        crate::log!(
            "admin",
            "the administrator helper is not installed at {}",
            helper.display()
        );
        done(Err(HELPER_MISSING.to_string()));
        return;
    }
    let mode = mode.to_string();
    let path = path.to_path_buf();
    let argv = command_with(&helper, &mode, &path);
    let refs: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
    let flags = gio::SubprocessFlags::STDIN_PIPE
        | gio::SubprocessFlags::STDOUT_PIPE
        | gio::SubprocessFlags::STDERR_PIPE;
    let subprocess = match gio::Subprocess::newv(&refs, flags) {
        Ok(subprocess) => subprocess,
        Err(error) => {
            crate::log!("admin", "cannot start pkexec: {error}");
            done(Err(format!(
                "Cannot start the administrator helper: {error}"
            )));
            return;
        }
    };
    let input = input.map(glib::Bytes::from_owned);
    glib::spawn_future_local(async move {
        let result = subprocess.communicate_future(input.as_ref()).await;
        let output = match result {
            Ok((stdout, stderr)) => Output {
                status: if subprocess.has_exited() {
                    subprocess.exit_status()
                } else {
                    -1
                },
                stdout: stdout.map(|bytes| bytes.to_vec()).unwrap_or_default(),
                stderr: stderr
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default(),
            },
            Err(error) => {
                crate::log!("admin", "the helper did not finish: {error}");
                done(Err(format!("The administrator helper failed: {error}")));
                return;
            }
        };
        crate::log!(
            "admin",
            "{mode} {} exited {}",
            path.display(),
            output.status
        );
        done(Ok(output));
    });
}

/// Read a file through the helper.
pub fn read(path: &Path, done: impl FnOnce(Result<Vec<u8>, String>) + 'static) {
    run("read", path, None, move |result| {
        done(result.and_then(Output::into_success))
    });
}

/// Write a file through the helper.
pub fn write(path: &Path, bytes: Vec<u8>, done: impl FnOnce(Result<(), String>) + 'static) {
    run("write", path, Some(bytes), move |result| {
        done(result.and_then(Output::into_success).map(|_| ()))
    });
}

/// A failed run's message, preferring the helper's own line over pkexec's
/// boilerplate.
fn failure_message(status: i32, stderr: &str) -> String {
    if status == 126 {
        return "Authorization was cancelled.".to_string();
    }
    if status == 127 {
        return "The administrator helper is not installed or not authorised.".to_string();
    }
    let line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let line = line.strip_prefix(LOG_PREFIX).unwrap_or(line).trim();
    if line.is_empty() {
        format!("The administrator helper exited with status {status}.")
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_pkexec_then_the_helper_then_the_path() {
        let command = command("write", Path::new("/etc/hosts"));
        assert_eq!(command[0], "pkexec");
        assert!(
            command[1]
                .to_string_lossy()
                .ends_with("gimbal-text-save-root"),
            "{command:?}"
        );
        assert_eq!(command[2], "write");
        assert_eq!(command[3], "/etc/hosts");
    }

    #[test]
    fn a_cancelled_prompt_has_its_own_message() {
        assert_eq!(failure_message(126, ""), "Authorization was cancelled.");
        assert!(failure_message(127, "").contains("not installed"));
    }

    #[test]
    fn the_helpers_last_line_wins() {
        let stderr = "pkexec: no\n[gimbal-text-save-root] refusing: the path is inside a protected directory\n";
        assert_eq!(
            failure_message(4, stderr),
            "refusing: the path is inside a protected directory"
        );
        assert_eq!(
            failure_message(9, "  \n"),
            "The administrator helper exited with status 9."
        );
    }

    #[test]
    fn a_debug_build_honours_the_environment_override() {
        let chosen = choose_helper(
            PathBuf::from("/usr/libexec/gimbal-text-save-root"),
            true,
            Some(PathBuf::from("/build/gimbal-text-save-root")),
            Some(PathBuf::from("/tmp/my-helper")),
            true,
        );
        assert_eq!(chosen, Path::new("/tmp/my-helper"));
    }

    #[test]
    fn a_debug_build_prefers_the_installed_helper() {
        let chosen = choose_helper(
            PathBuf::from("/usr/libexec/gimbal-text-save-root"),
            true,
            Some(PathBuf::from("/build/gimbal-text-save-root")),
            None,
            true,
        );
        assert_eq!(chosen, Path::new("/usr/libexec/gimbal-text-save-root"));
    }

    #[test]
    fn a_debug_build_falls_back_to_the_binary_folder() {
        let chosen = choose_helper(
            PathBuf::from("/usr/libexec/gimbal-text-save-root"),
            false,
            Some(PathBuf::from("/build/gimbal-text-save-root")),
            None,
            true,
        );
        assert_eq!(chosen, Path::new("/build/gimbal-text-save-root"));
    }

    #[test]
    fn a_release_build_uses_only_the_installed_path() {
        let installed = PathBuf::from("/usr/libexec/gimbal-text-save-root");
        let chosen = choose_helper(
            installed.clone(),
            false,
            Some(PathBuf::from("/home/user/.local/bin/gimbal-text-save-root")),
            Some(PathBuf::from("/tmp/my-helper")),
            false,
        );
        assert_eq!(chosen, installed);
        assert_eq!(HELPER_MISSING, "The administrator helper isn't installed.");
    }

    #[test]
    fn a_zero_status_returns_the_bytes() {
        let output = Output {
            status: 0,
            stdout: b"one\n".to_vec(),
            stderr: String::new(),
        };
        assert_eq!(output.into_success().unwrap(), b"one\n");
    }
}
