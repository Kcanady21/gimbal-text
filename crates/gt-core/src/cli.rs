// SPDX-License-Identifier: GPL-3.0-or-later
//! The command line: `gimbal-text [OPTION…] [FILE[:LINE[:COL]]]…`.
//!
//! The parser is pure. It takes the arguments and an `exists` test for
//! ambiguous names, so a test can decide what is on "disk". `gt-ui` passes
//! `Path::exists`; the app then resolves relative paths against the caller's
//! working directory, which only `GApplicationCommandLine` knows.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::paths;

pub const HELP: &str = "\
Usage:
  gimbal-text [OPTION…] [FOLDER] [FILE[:LINE[:COL]]]…

  A FOLDER becomes the window's project and is shown in the sidebar.
  Each FILE opens as a tab in the running window, or starts Gimbal Text.
  A FILE may be followed by a 1-based line and column, as in FILE:12:3.
  A +LINE before a FILE puts the cursor on that line, as in Vim.

Options:
  -s, --session NAME Open a named session instead of the current one
  -n, --new-window   Open the folder and files in a new window
  -w, --wait         Wait until the opened tabs are closed
  -h, --help         Show this help and exit
  -V, --version      Show the version and exit
";

/// Whether this process runs as root, as it does under `sudo`. The app never
/// does: under `sudo` it can't reach the desktop's display (sudo drops
/// `WAYLAND_DISPLAY`, so GTK only says "Failed to open display"), and an editor
/// running as root can change any file. Saving a system file goes through
/// `pkexec` and `gimbal-text-save-root` instead (gt-ui `root.rs`).
pub fn running_as_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// What `gimbal-text` prints, instead of starting, when it runs as root.
/// `args` are the arguments after the program name; the suggested command
/// repeats them.
pub fn root_refusal(args: &[OsString]) -> String {
    let mut command = String::from("gimbal-text");
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(&arg.to_string_lossy()));
    }
    format!(
        "\
Gimbal Text doesn't run with sudo or as root.

Under sudo it can't open a window on your screen, and an editor running as
root could change any file on the system by mistake. Run it as yourself:

    {command}

It can still edit system files: when you save one that needs administrator
rights, it asks for your password and saves just that file.
"
    )
}

/// `arg` as one shell word: unchanged when it only has characters the shell
/// leaves alone, otherwise in single quotes.
fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:+=@%,-".contains(c));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// One file to open. `line` and `column` are 1-based, as the user typed them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// A validated command line. `files` keeps the order given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandLine {
    pub help: bool,
    pub version: bool,
    pub new_window: bool,
    pub wait: bool,
    /// `--session NAME`: open this named session.
    pub session: Option<String>,
    /// The first directory argument, which becomes the window's project.
    pub folder: Option<PathBuf>,
    pub files: Vec<OpenRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Parse with the real filesystem deciding ambiguous names and directories.
pub fn parse(args: &[OsString]) -> Result<CommandLine, Error> {
    parse_with_dirs(args, |path| path.exists(), |path| path.is_dir())
}

/// Parse with a caller-supplied existence test; every existing name is a file.
///
/// An argument that names an existing file is a path even when it contains
/// `:` (or a `+` line would otherwise claim it). Otherwise the last one or two
/// colon-separated numbers are a position:
///
/// - `notes:12` is `notes` at line 12, unless `notes:12` itself exists;
/// - `notes:12:3` is `notes` at line 12, column 3, unless that whole name
///   exists;
/// - `notes:` and `notes:12:x` are paths.
pub fn parse_with(args: &[OsString], exists: impl Fn(&Path) -> bool) -> Result<CommandLine, Error> {
    parse_with_dirs(args, exists, |_| false)
}

/// Parse with both tests. An argument classified as a directory becomes the
/// window's project; the first one wins, and later folders are ignored.
pub fn parse_with_dirs(
    args: &[OsString],
    exists: impl Fn(&Path) -> bool,
    is_dir: impl Fn(&Path) -> bool,
) -> Result<CommandLine, Error> {
    let mut command_line = CommandLine::default();
    let mut pending_line = None;
    let mut options = true;

    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument.to_str();
        if options {
            if let Some(value) = text.and_then(|value| value.strip_prefix("--session=")) {
                set_session(&mut command_line, value)?;
                continue;
            }
            match text {
                Some("--") => {
                    options = false;
                    continue;
                }
                Some("-s") | Some("--session") => {
                    let Some(value) = iter.next() else {
                        return Err(Error::new("--session needs a name"));
                    };
                    let Some(value) = value.to_str() else {
                        return Err(Error::new("a session name must be UTF-8"));
                    };
                    set_session(&mut command_line, value)?;
                    continue;
                }
                Some("-n") | Some("--new-window") => {
                    command_line.new_window = true;
                    continue;
                }
                Some("-w") | Some("--wait") => {
                    command_line.wait = true;
                    continue;
                }
                Some("-h") | Some("--help") => {
                    command_line.help = true;
                    continue;
                }
                Some("-V") | Some("--version") => {
                    command_line.version = true;
                    continue;
                }
                Some(value) if value.starts_with('-') && value != "-" => {
                    return Err(Error::new(format!("unknown option {value:?}")));
                }
                _ => {}
            }
            if let Some(line) = text.and_then(plus_line) {
                if line == 0 {
                    return Err(Error::new("line numbers start at 1"));
                }
                pending_line = Some(line);
                continue;
            }
        }

        let (path, line, column) = split_position(argument, &exists)?;
        if is_dir(&path) {
            if command_line.folder.is_none() {
                command_line.folder = Some(path);
            }
            // A line has no meaning for a folder; drop it rather than fail.
            pending_line = None;
            continue;
        }
        let line = line.or(pending_line.take());
        command_line.files.push(OpenRequest { path, line, column });
    }

    if let Some(line) = pending_line {
        return Err(Error::new(format!(
            "+{line} must be followed by a file name"
        )));
    }
    Ok(command_line)
}

/// A session name must be usable as a file name and must not be given twice.
fn set_session(command_line: &mut CommandLine, name: &str) -> Result<(), Error> {
    let name = name.trim();
    if !crate::session::valid_name(name) {
        return Err(Error::new(format!("{name:?} is not a valid session name")));
    }
    if command_line.session.is_some() {
        return Err(Error::new("--session was given twice"));
    }
    command_line.session = Some(name.to_string());
    Ok(())
}

/// `+123` → 123. A lone `+` or a non-numeric rest is an ordinary path.
fn plus_line(value: &str) -> Option<u32> {
    let rest = value.strip_prefix('+')?;
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

/// Split `FILE[:LINE[:COL]]` into its path and 1-based position, using `exists`
/// to leave a real name that contains a colon whole. The command line and
/// quick open share these rules.
pub fn split_position(
    argument: &OsStr,
    exists: &impl Fn(&Path) -> bool,
) -> Result<(PathBuf, Option<u32>, Option<u32>), Error> {
    let whole = PathBuf::from(argument);
    if exists(&whole) || admin_path_exists(&whole, exists) {
        return Ok((whole, None, None));
    }
    // Non-UTF-8 names cannot carry a position the user typed as text.
    let Some(text) = argument.to_str() else {
        return Ok((whole, None, None));
    };
    let Some((prefix, last)) = text.rsplit_once(':') else {
        return Ok((whole, None, None));
    };
    if prefix.is_empty() {
        return Ok((whole, None, None));
    }
    let Some(last) = suffix_number(last)? else {
        return Ok((whole, None, None));
    };

    // A second numeric suffix is a line; the last one is the column.
    if let Some((path, second)) = prefix.rsplit_once(':')
        && !path.is_empty()
        && let Some(second) = suffix_number(second)?
    {
        return Ok((PathBuf::from(path), Some(second), Some(last)));
    }
    Ok((PathBuf::from(prefix), Some(last), None))
}

/// An `admin://` URI names the same file through GVfs; check its plain path
/// so `admin:///tmp/a:12` that exists is not split into a position.
fn admin_path_exists(path: &Path, exists: &impl Fn(&Path) -> bool) -> bool {
    path.to_str()
        .and_then(paths::admin_path)
        .is_some_and(|plain| exists(&plain))
}

/// `Some(None)` when the text is not all digits, `Some(Some(n))` when it is.
fn suffix_number(text: &str) -> Result<Option<u32>, Error> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(None);
    }
    let value: u32 = text
        .parse()
        .map_err(|_| Error::new(format!("{text:?} is too large for a line or column")))?;
    if value == 0 {
        return Err(Error::new("line and column numbers start at 1"));
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_root_message_repeats_the_command_without_sudo() {
        let args = [
            OsString::from("/etc/nixos/configuration.nix"),
            OsString::from("+12"),
        ];
        let message = root_refusal(&args);
        assert!(message.starts_with("Gimbal Text doesn't run with sudo or as root."));
        assert!(message.contains("\n    gimbal-text /etc/nixos/configuration.nix +12\n"));
        assert!(message.contains("asks for your password"));
        assert!(!message.contains("sudo gimbal-text"));
    }

    #[test]
    fn the_suggested_command_quotes_what_the_shell_would_split() {
        let args = [
            OsString::from("/home/k/03.) Code/a b.txt"),
            OsString::from("it's"),
            OsString::from(""),
        ];
        let message = root_refusal(&args);
        assert!(
            message.contains("gimbal-text '/home/k/03.) Code/a b.txt' 'it'\\''s' ''\n"),
            "{message}"
        );
        assert_eq!(root_refusal(&[]).lines().nth(5), Some("    gimbal-text"));
    }

    #[test]
    fn tests_do_not_run_as_root() {
        // The check itself: a normal test run is not root.
        assert!(!running_as_root());
    }

    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn nothing(_: &Path) -> bool {
        false
    }

    #[test]
    fn a_plain_path_opens_at_its_start() {
        let command_line = parse_with(&args(&["/tmp/notes.md"]), nothing).unwrap();
        assert_eq!(
            command_line.files,
            [OpenRequest {
                path: PathBuf::from("/tmp/notes.md"),
                line: None,
                column: None,
            }]
        );
        assert!(!command_line.new_window);
        assert!(!command_line.wait);
    }

    #[test]
    fn an_existing_name_with_a_colon_stays_a_path() {
        let exists = |path: &Path| path == Path::new("/tmp/a:12");
        let command_line = parse_with(&args(&["/tmp/a:12"]), exists).unwrap();
        assert_eq!(command_line.files[0].path, Path::new("/tmp/a:12"));
        assert_eq!(command_line.files[0].line, None);
    }

    #[test]
    fn a_line_and_column_follow_the_file() {
        let command_line = parse_with(&args(&["/tmp/a:12"]), nothing).unwrap();
        assert_eq!(command_line.files[0].path, Path::new("/tmp/a"));
        assert_eq!(command_line.files[0].line, Some(12));
        assert_eq!(command_line.files[0].column, None);

        let command_line = parse_with(&args(&["/tmp/a:12:3"]), nothing).unwrap();
        assert_eq!(command_line.files[0].path, Path::new("/tmp/a"));
        assert_eq!(command_line.files[0].line, Some(12));
        assert_eq!(command_line.files[0].column, Some(3));
    }

    #[test]
    fn a_non_numeric_suffix_is_part_of_the_path() {
        for argument in ["/tmp/a:b", "/tmp/a:12:x", "/tmp/a:"] {
            let command_line = parse_with(&args(&[argument]), nothing).unwrap();
            assert_eq!(command_line.files[0].path, Path::new(argument));
            assert_eq!(command_line.files[0].line, None);
        }
    }

    #[test]
    fn only_two_numeric_suffixes_are_read() {
        let command_line = parse_with(&args(&["/tmp/a:1:2:3"]), nothing).unwrap();
        assert_eq!(command_line.files[0].path, Path::new("/tmp/a:1"));
        assert_eq!(command_line.files[0].line, Some(2));
        assert_eq!(command_line.files[0].column, Some(3));
    }

    #[test]
    fn a_plus_line_sets_the_next_files_line() {
        let command_line = parse_with(&args(&["+42", "/tmp/a", "/tmp/b"]), nothing).unwrap();
        assert_eq!(command_line.files[0].line, Some(42));
        assert_eq!(command_line.files[1].line, None);
    }

    #[test]
    fn a_files_own_suffix_wins_over_a_plus_line() {
        let command_line = parse_with(&args(&["+42", "/tmp/a:7"]), nothing).unwrap();
        assert_eq!(command_line.files[0].line, Some(7));
    }

    #[test]
    fn a_plus_line_needs_a_file() {
        let error = parse_with(&args(&["+4"]), nothing).unwrap_err();
        assert!(error.to_string().contains("followed by a file"), "{error}");
    }

    #[test]
    fn positions_start_at_one() {
        for argument in ["/tmp/a:0", "/tmp/a:0:2", "/tmp/a:1:0"] {
            let error = parse_with(&args(&[argument]), nothing).unwrap_err();
            assert!(error.to_string().contains("start at 1"), "{error}");
        }
        let error = parse_with(&args(&["+0", "/tmp/a"]), nothing).unwrap_err();
        assert!(error.to_string().contains("start at 1"), "{error}");
    }

    #[test]
    fn too_large_a_position_is_refused() {
        let error = parse_with(&args(&["/tmp/a:999999999999"]), nothing).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
    }

    #[test]
    fn options_are_read_before_the_files() {
        let command_line =
            parse_with(&args(&["-n", "--wait", "/tmp/a", "--new-window"]), nothing).unwrap();
        assert!(command_line.new_window);
        assert!(command_line.wait);
        assert_eq!(command_line.files.len(), 1);
    }

    #[test]
    fn a_double_dash_ends_the_options() {
        let command_line = parse_with(&args(&["--", "--wait", "+12"]), nothing).unwrap();
        assert!(!command_line.wait);
        assert_eq!(command_line.files[0].path, Path::new("--wait"));
        assert_eq!(command_line.files[1].path, Path::new("+12"));
        assert_eq!(command_line.files[1].line, None);
    }

    #[test]
    fn an_unknown_option_is_refused() {
        let error = parse_with(&args(&["--standalone"]), nothing).unwrap_err();
        assert!(error.to_string().contains("unknown option"), "{error}");
    }

    #[test]
    fn a_session_name_is_read_in_both_spellings() {
        let command_line = parse_with(&args(&["--session", "Thesis"]), nothing).unwrap();
        assert_eq!(command_line.session.as_deref(), Some("Thesis"));
        let command_line = parse_with(&args(&["--session=Default", "/tmp/a"]), nothing).unwrap();
        assert_eq!(command_line.session.as_deref(), Some("Default"));
        assert_eq!(command_line.files.len(), 1);
        let error = parse_with(&args(&["--session"]), nothing).unwrap_err();
        assert!(error.to_string().contains("needs a name"), "{error}");
        let error = parse_with(&args(&["--session", "a/b"]), nothing).unwrap_err();
        assert!(
            error.to_string().contains("not a valid session name"),
            "{error}"
        );
    }

    #[test]
    fn help_and_version_are_flags() {
        assert!(parse_with(&args(&["--help"]), nothing).unwrap().help);
        assert!(parse_with(&args(&["-V"]), nothing).unwrap().version);
    }

    #[test]
    fn an_admin_uri_keeps_its_scheme_for_the_app() {
        let exists = |path: &Path| path == Path::new("/etc/hosts");
        let command_line = parse_with(&args(&["admin:///etc/hosts"]), exists).unwrap();
        assert_eq!(command_line.files[0].path, Path::new("admin:///etc/hosts"));

        let command_line = parse_with(&args(&["admin:///etc/hosts:12"]), nothing).unwrap();
        assert_eq!(command_line.files[0].path, Path::new("admin:///etc/hosts"));
        assert_eq!(command_line.files[0].line, Some(12));
    }

    #[test]
    fn a_relative_path_is_left_for_the_app_to_resolve() {
        let command_line = parse_with(&args(&["notes.md"]), nothing).unwrap();
        assert!(command_line.files[0].path.is_relative());
    }

    #[test]
    fn an_existing_directory_becomes_the_project() {
        let exists = |path: &Path| path == Path::new("/work");
        let is_dir = |path: &Path| path == Path::new("/work");
        let command_line =
            parse_with_dirs(&args(&["/work", "/work/a.txt"]), exists, is_dir).unwrap();
        assert_eq!(command_line.folder, Some(PathBuf::from("/work")));
        assert_eq!(command_line.files.len(), 1);
        assert_eq!(command_line.files[0].path, Path::new("/work/a.txt"));
    }

    #[test]
    fn only_the_first_folder_wins() {
        let is_dir = |path: &Path| path == Path::new("/one") || path == Path::new("/two");
        let command_line = parse_with_dirs(&args(&["/one", "/two"]), |_| true, is_dir).unwrap();
        assert_eq!(command_line.folder, Some(PathBuf::from("/one")));
        assert!(command_line.files.is_empty());
    }

    #[test]
    fn a_folder_with_a_numeric_suffix_is_still_a_folder() {
        let is_dir = |path: &Path| path == Path::new("/tmp/v2");
        let command_line = parse_with_dirs(&args(&["/tmp/v2:12"]), |_| false, is_dir).unwrap();
        assert_eq!(command_line.folder, Some(PathBuf::from("/tmp/v2")));
        assert!(command_line.files.is_empty());
    }

    #[test]
    fn new_window_applies_to_a_folder_too() {
        let is_dir = |path: &Path| path == Path::new("/work");
        let command_line = parse_with_dirs(&args(&["-n", "/work"]), |_| true, is_dir).unwrap();
        assert!(command_line.new_window);
        assert_eq!(command_line.folder, Some(PathBuf::from("/work")));
    }
}
