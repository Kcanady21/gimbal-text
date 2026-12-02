// SPDX-License-Identifier: GPL-3.0-or-later
//! The built-in server table, `PATH` detection and the root a server runs in.
//!
//! The languages are GtkSourceView's ids, checked against the installed
//! `sourceview5` language list: `nix`, `rust`, `python`, `sh`, `markdown`, `r`.
//! Every entry starts only when its program is found; a config entry may
//! replace the command or turn one off.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::config::Config;

use super::nixd;

/// One language's built-in server choices, in preference order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Builtin {
    pub language: &'static str,
    /// The GUI's name for the language, used by Settings.
    pub label: &'static str,
    pub commands: &'static [&'static [&'static str]],
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        language: "nix",
        label: "Nix",
        commands: &[&["nixd"]],
    },
    Builtin {
        language: "rust",
        label: "Rust",
        commands: &[&["rust-analyzer"]],
    },
    Builtin {
        language: "python",
        label: "Python",
        commands: &[
            &["basedpyright-langserver", "--stdio"],
            &["pyright-langserver", "--stdio"],
        ],
    },
    Builtin {
        language: "sh",
        label: "Shell",
        commands: &[&["bash-language-server", "start"]],
    },
    Builtin {
        language: "markdown",
        label: "Markdown",
        commands: &[&["marksman", "server"]],
    },
    Builtin {
        language: "r",
        label: "R",
        commands: &[&["R", "--slave", "-e", "languageserver::run()"]],
    },
];

/// The folders that mark a project for root detection. `DESCRIPTION` is R's
/// package marker and is only consulted for `r`.
const MARKERS: &[&str] = &["Cargo.toml", "flake.nix", "pyproject.toml", ".git"];

pub fn builtin(language: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|entry| entry.language == language)
}

/// The built-in command found first on `PATH`, before any config override.
pub fn builtin_command(language: &str, path: Option<&OsStr>) -> Option<Vec<String>> {
    let entry = builtin(language)?;
    entry.commands.iter().find_map(|command| {
        let program = command.first()?;
        program_on_path(program, path).then(|| command.iter().map(|s| s.to_string()).collect())
    })
}

/// A configured command, else the first built-in one on `PATH`. Disabled is
/// checked by [`resolve`], not here, so Settings can show the command of a
/// switched-off server.
pub fn command_for(language: &str, config: &Config, path: Option<&OsStr>) -> Option<Vec<String>> {
    let over = config.lsp.get(language);
    if let Some(command) = over.and_then(|over| over.command.clone())
        && !command.is_empty()
    {
        let program = &command[0];
        return program_on_path(program, path).then_some(command);
    }
    builtin_command(language, path)
}

/// The command that would run if this language were enabled, whether or not
/// the program was found. Settings shows this next to the switch.
pub fn configured_command(language: &str, config: &Config) -> Option<Vec<String>> {
    config
        .lsp
        .get(language)
        .and_then(|over| over.command.clone())
        .or_else(|| {
            builtin(language)?
                .commands
                .first()
                .map(|command| command.iter().map(|s| s.to_string()).collect())
        })
}

/// Whether `program` is an executable file. A name with a slash is a path; a
/// bare name is searched in `PATH`'s entries from left to right.
pub fn program_on_path(program: &str, path: Option<&OsStr>) -> bool {
    if program.is_empty() {
        return false;
    }
    let candidate = Path::new(program);
    if candidate.components().count() > 1 || candidate.is_absolute() {
        return is_executable(candidate);
    }
    let Some(path) = path else {
        return false;
    };
    for folder in std::env::split_paths(path) {
        let folder = if folder.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            folder
        };
        if is_executable(&folder.join(program)) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The server's root for `path`. The window's project wins when the file is
/// inside it; otherwise the nearest parent with a marker, else the file's own
/// folder.
pub fn root_for(path: &Path, project: Option<&Path>, language: &str) -> PathBuf {
    if let Some(project) = project
        && path.starts_with(project)
    {
        return project.to_path_buf();
    }
    let Some(folder) = path.parent() else {
        return PathBuf::from(".");
    };
    let mut current = Some(folder);
    while let Some(directory) = current {
        if MARKERS.iter().any(|marker| directory.join(marker).exists())
            || (language == "r" && directory.join("DESCRIPTION").exists())
        {
            return directory.to_path_buf();
        }
        current = directory.parent();
    }
    folder.to_path_buf()
}

/// One server to start: its language, command, settings and root.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedServer {
    pub language: String,
    pub root: PathBuf,
    pub command: Vec<String>,
    pub settings: Option<Json>,
    pub startup_note: Option<String>,
}

impl ResolvedServer {
    pub fn name(&self) -> String {
        super::server_name(&self.command)
    }
}

/// The server for `language` reading `path`, or `None` when it is disabled or
/// its program is not on `PATH`.
pub fn resolve(
    language: &str,
    path: &Path,
    project: Option<&Path>,
    config: &Config,
    path_env: Option<&OsStr>,
) -> Option<ResolvedServer> {
    let over = config.lsp.get(language);
    if over.and_then(|over| over.enabled) == Some(false) {
        return None;
    }
    let command = command_for(language, config, path_env)?;
    let overrides = over.and_then(|over| over.settings.as_ref());
    let (settings, startup_note) = if language == "nix"
        && matches!(
            super::server_name(&command).as_str(),
            "nixd" | "nixd-unwrapped"
        ) {
        let flake = nixd::find_flake(project).filter(|folder| folder.to_str().is_some());
        let hostname = nixd::hostname();
        let nixfmt = program_on_path("nixfmt", path_env);
        let settings = nixd::settings(flake.as_deref(), &hostname, nixfmt, overrides);
        let selection = flake.as_ref().map_or_else(
            || "no system flake, using nixd defaults".to_owned(),
            |flake| {
                format!(
                    "flake {}, configuration by hostname {hostname:?} (first by name if missing)",
                    flake.display()
                )
            },
        );
        let formatting = settings
            .as_ref()
            .and_then(|settings| settings.pointer("/formatting/command"));
        let note = format!(
            "nixd settings: {selection}, user overrides {}, formatting command {}",
            overrides.is_some(),
            formatting.map_or_else(|| "unset".to_owned(), ToString::to_string)
        );
        (settings, Some(note))
    } else {
        (overrides.cloned(), None)
    };
    Some(ResolvedServer {
        language: language.to_string(),
        root: root_for(path, project, language),
        command,
        settings,
        startup_note,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::config::LspOverride;

    fn config_with(language: &str, over: LspOverride) -> Config {
        let mut config = Config::default();
        config.lsp.insert(language.to_string(), over);
        config
    }

    fn scratch(tag: &str) -> PathBuf {
        let base =
            std::env::temp_dir().join(format!("gimbal-text-lsp-{tag}-{}", std::process::id()));
        for attempt in 0.. {
            let path = base.with_extension(attempt.to_string());
            match std::fs::create_dir(&path) {
                Ok(()) => return path,
                Err(code) if code.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(code) => panic!("{code}"),
            }
        }
        unreachable!("unbounded scratch sequence")
    }

    fn make_executable(path: &Path) {
        std::fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    #[test]
    fn every_builtin_language_has_a_command() {
        for entry in BUILTINS {
            assert!(
                !entry.commands.is_empty(),
                "{} has no command",
                entry.language
            );
            assert_eq!(
                builtin(entry.language).map(|e| e.language),
                Some(entry.language)
            );
            assert!(
                !configured_command(entry.language, &Config::default())
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(builtin("text").is_none());
    }

    #[test]
    fn path_detection_finds_an_executable_in_a_scratch_folder() {
        let folder = scratch("path");
        let program = folder.join("fake-server");
        make_executable(&program);
        let path = std::env::join_paths([&folder]).unwrap();
        assert!(program_on_path("fake-server", Some(&path)));
        assert!(program_on_path(program.to_str().unwrap(), None));
        assert!(!program_on_path("missing-server", Some(&path)));

        // A plain file is not executable.
        let plain = folder.join("plain");
        std::fs::write(&plain, b"text").unwrap();
        let mut permissions = std::fs::metadata(&plain).unwrap().permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&plain, permissions).unwrap();
        assert!(!program_on_path("plain", Some(&path)));

        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_python_entry_falls_back_to_pyright() {
        let folder = scratch("python");
        let pyright = folder.join("pyright-langserver");
        make_executable(&pyright);
        let path = std::env::join_paths([&folder]).unwrap();
        let command = builtin_command("python", Some(&path)).unwrap();
        assert_eq!(command, vec!["pyright-langserver", "--stdio"]);

        let based = folder.join("basedpyright-langserver");
        make_executable(&based);
        let command = builtin_command("python", Some(&path)).unwrap();
        assert_eq!(command, vec!["basedpyright-langserver", "--stdio"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_project_root_wins_then_the_nearest_marker() {
        let folder = scratch("root");
        let project = folder.join("project");
        let package = project.join("crate/src");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(project.join("Cargo.toml"), b"[package]\n").unwrap();
        let flake = folder.join("flake-project");
        std::fs::create_dir_all(flake.join("src")).unwrap();
        std::fs::write(flake.join("flake.nix"), b"{}\n").unwrap();
        let file = package.join("main.rs");

        assert_eq!(
            root_for(&file, Some(&project), "rust"),
            project,
            "the window's project"
        );
        assert_eq!(
            root_for(&file, None, "rust"),
            project,
            "the nearest marker without a project"
        );
        assert_eq!(
            root_for(&package.join("notes.txt"), None, "markdown"),
            project,
            "a folder's marker still applies"
        );
        assert_eq!(
            root_for(&flake.join("src/default.nix"), None, "nix"),
            flake,
            "flake.nix marks a Nix root"
        );

        let outside = folder.join("elsewhere/deep/file.r");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        let r_project = folder.join("r-package");
        std::fs::create_dir_all(&r_project).unwrap();
        std::fs::write(r_project.join("DESCRIPTION"), b"Package: x\n").unwrap();
        let r_file = r_project.join("analysis.R");
        assert_eq!(
            root_for(&r_file, Some(&project), "r"),
            r_project,
            "DESCRIPTION marks R's root"
        );
        assert_eq!(
            root_for(&outside, None, "rust"),
            outside.parent().unwrap(),
            "DESCRIPTION is not a Rust marker"
        );

        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn an_override_replaces_the_command_and_off_skips_the_server() {
        let folder = scratch("over");
        let program = folder.join("my-server");
        make_executable(&program);
        let path = std::env::join_paths([&folder]).unwrap();
        let over = LspOverride {
            command: Some(vec![
                program.to_string_lossy().into_owned(),
                "--stdio".into(),
            ]),
            enabled: None,
            settings: Some(serde_json::json!({"one": 1})),
        };
        let config = config_with("rust", over);
        let file = folder.join("main.rs");
        let resolved = resolve("rust", &file, None, &config, Some(&path)).unwrap();
        assert_eq!(resolved.command[0], program.to_string_lossy());
        assert_eq!(resolved.settings, Some(serde_json::json!({"one": 1})));
        assert_eq!(resolved.root, folder);

        let over = LspOverride {
            enabled: Some(false),
            ..LspOverride::default()
        };
        let config = config_with("rust", over);
        assert!(resolve("rust", &file, None, &config, Some(&path)).is_none());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_missing_program_resolves_to_no_server() {
        let config = Config {
            lsp: BTreeMap::new(),
            ..Config::default()
        };
        let file = Path::new("/tmp/project/src/main.rs");
        assert!(
            resolve(
                "rust",
                file,
                None,
                &config,
                Some(OsStr::new("/nonexistent"))
            )
            .is_none()
        );
        assert!(resolve("unknown-language", file, None, &config, None).is_none());
    }
}
