// SPDX-License-Identifier: GPL-3.0-or-later
//! The config file, `$XDG_CONFIG_HOME/gimbal-text/config.toml`.
//!
//! Values are read once at start. Anything invalid is replaced by its
//! default and reported to the caller in [`Loaded::warnings`], which the UI
//! logs: the app never fails to start because of config.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item};

pub const MIN_SCALE: f64 = 0.50;
pub const MAX_SCALE: f64 = 1.00;
pub const DEFAULT_SCALE: f64 = 1.00;
pub const MIN_OPACITY: f64 = 0.50;
pub const MAX_OPACITY: f64 = 1.00;
pub const DEFAULT_OPACITY: f64 = 0.85;

/// Every action's shortcut until the keybinding editor (M2) writes an entry
/// into `[shortcuts]`. GNOME-style, as Kyle chose on Nov 30.
///
/// The three `view.scale-*` commands have no default: their old
/// `<Control>plus`/`minus`/`0` bindings belong to M1b's text zoom, and
/// `<Control>plus` needs Shift on a US layout anyway. They stay commands and
/// ☰ menu entries, and a user can still bind them in `[shortcuts]`.
pub const DEFAULT_SHORTCUTS: &[(&str, &str)] =
    &[("app.quit", "<Control>q"), ("window.new", "<Control>n")];

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The interface scale, 0.50–1.00.
    pub scale: f64,
    /// The window opacity, 0.50–1.00.
    pub opacity: f64,
    /// A UI font override; `None` follows the desktop.
    pub font: Option<String>,
    /// An editor font override; `None` follows the desktop's monospace font.
    pub editor_font: Option<String>,
    /// Command name → GTK accelerator string. Empty means the defaults.
    pub shortcuts: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: DEFAULT_SCALE,
            opacity: DEFAULT_OPACITY,
            font: None,
            editor_font: None,
            shortcuts: BTreeMap::new(),
        }
    }
}

impl Config {
    /// The shortcut for `command`: the config's entry, else the default.
    pub fn shortcut(&self, command: &str) -> Option<&str> {
        self.shortcuts
            .get(command)
            .map(String::as_str)
            .or_else(|| default_shortcut(command))
    }
}

pub fn default_shortcut(command: &str) -> Option<&'static str> {
    DEFAULT_SHORTCUTS
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, shortcut)| *shortcut)
}

/// A config load: the values plus every warning worth logging.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
}

/// `$XDG_CONFIG_HOME/gimbal-text/config.toml`, or under `$HOME/.config`.
pub fn default_path() -> Option<PathBuf> {
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(config_home).join("gimbal-text/config.toml"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".config/gimbal-text/config.toml"))
}

/// Read `path`. A missing file is the defaults, silently; any other read
/// error is a warning and the defaults.
pub fn load(path: Option<&Path>) -> Loaded {
    let Some(path) = path else {
        return Loaded::default();
    };
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
        Err(error) => Loaded {
            warnings: vec![format!("{}: {error}", path.display())],
            ..Loaded::default()
        },
    }
}

/// Parse config text. Never fails: every bad value becomes its default with
/// one warning.
pub fn parse(text: &str) -> Loaded {
    let mut loaded = Loaded::default();
    let document: DocumentMut = match text.parse() {
        Ok(document) => document,
        Err(error) => {
            loaded
                .warnings
                .push(format!("config: not valid TOML, using defaults ({error})"));
            return loaded;
        }
    };

    for (key, item) in document.as_table().iter() {
        match key {
            "scale" => {
                loaded.config.scale = number(
                    key,
                    item,
                    MIN_SCALE,
                    MAX_SCALE,
                    DEFAULT_SCALE,
                    &mut loaded.warnings,
                );
            }
            "opacity" => {
                loaded.config.opacity = number(
                    key,
                    item,
                    MIN_OPACITY,
                    MAX_OPACITY,
                    DEFAULT_OPACITY,
                    &mut loaded.warnings,
                );
            }
            "font" => loaded.config.font = font(key, item, &mut loaded.warnings),
            "editor_font" => loaded.config.editor_font = font(key, item, &mut loaded.warnings),
            "shortcuts" => shortcuts(item, &mut loaded.config.shortcuts, &mut loaded.warnings),
            other => loaded
                .warnings
                .push(format!("{other}: unknown key, ignored")),
        }
    }
    loaded
}

fn number(
    key: &str,
    item: &Item,
    min: f64,
    max: f64,
    default: f64,
    warnings: &mut Vec<String>,
) -> f64 {
    let Some(value) = item
        .as_float()
        .or_else(|| item.as_integer().map(|value| value as f64))
    else {
        warnings.push(format!("{key}: expected a number, using {default}"));
        return default;
    };
    if !(min..=max).contains(&value) {
        warnings.push(format!(
            "{key}: {value} is outside {min}–{max}, using {default}"
        ));
        return default;
    }
    value
}

fn font(key: &str, item: &Item, warnings: &mut Vec<String>) -> Option<String> {
    match item.as_str() {
        Some(text) => {
            let text = text.trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        None => {
            warnings.push(format!("{key}: expected a string, ignored"));
            None
        }
    }
}

fn shortcuts(item: &Item, out: &mut BTreeMap<String, String>, warnings: &mut Vec<String>) {
    let Some(table) = item.as_table_like() else {
        warnings.push("shortcuts: expected a table, ignored".to_string());
        return;
    };
    collect_shortcuts("", table, out, warnings);
}

/// A command name contains dots, which TOML reads as nested tables:
/// `app.quit = "..."` arrives as `app` → `quit`. Join the nesting back with
/// dots so both the quoted (`"app.quit"`) and the natural dotted forms work.
fn collect_shortcuts(
    prefix: &str,
    table: &dyn toml_edit::TableLike,
    out: &mut BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) {
    for (key, item) in table.iter() {
        let command = if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}.{key}")
        };
        if let Some(nested) = item.as_table_like() {
            collect_shortcuts(&command, nested, out, warnings);
            continue;
        }
        let Some(accelerator) = item.as_str() else {
            warnings.push(format!("shortcuts.{command}: expected a string, ignored"));
            continue;
        };
        if accelerator.trim().is_empty() {
            warnings.push(format!("shortcuts.{command}: empty shortcut, ignored"));
            continue;
        }
        if crate::command::spec(&command).is_none() {
            warnings.push(format!("shortcuts.{command}: unknown command, ignored"));
            continue;
        }
        out.insert(command, accelerator.trim().to_string());
    }
}

/// Write one key back, keeping everything else in the file (including the
/// user's comments). The temporary file and rename keep a torn write from
/// ever being read as config.
///
/// A missing file is started empty. A file that cannot be read, or is not
/// valid TOML, is left untouched and the error returned: overwriting it would
/// lose every other key, and a hand-editing typo must not wipe the config.
pub fn write_scale(path: &Path, scale: f64) -> std::io::Result<()> {
    write_key(path, "scale", toml_edit::value(scale))
}

fn write_key(path: &Path, key: &str, value: toml_edit::Item) -> std::io::Result<()> {
    let mut document = match std::fs::read_to_string(path) {
        Ok(text) => text
            .parse::<DocumentMut>()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DocumentMut::new(),
        Err(error) => return Err(error),
    };
    document[key] = value;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, document.to_string())?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_briefs_values() {
        let config = Config::default();
        assert_eq!(config.scale, 1.00);
        assert_eq!(config.opacity, 0.85);
        assert!(config.font.is_none());
        assert!(config.editor_font.is_none());
        assert!(config.shortcuts.is_empty());
        assert_eq!(config.shortcut("app.quit"), Some("<Control>q"));
    }

    // The editor's text zoom in M1b owns Ctrl+= / Ctrl+− / Ctrl+0, so no
    // default shortcut may take those keys (the UI scale has none).
    #[test]
    fn no_default_shortcut_takes_the_text_zoom_keys() {
        const M1B_KEYS: [&str; 4] = [
            "<Control>plus",
            "<Control>equal",
            "<Control>minus",
            "<Control>0",
        ];
        for (command, shortcut) in DEFAULT_SHORTCUTS {
            assert!(
                !M1B_KEYS.contains(shortcut),
                "{command} takes {shortcut}, which M1b's text zoom needs"
            );
        }
    }

    #[test]
    fn a_missing_file_is_the_defaults_with_no_warning() {
        let path = std::env::temp_dir().join(format!(
            "gimbal-text-config-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let loaded = load(Some(&path));
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn every_value_is_read() {
        let loaded = parse(
            r#"
            scale = 0.8
            opacity = 0.6
            font = "Fira Sans"
            editor_font = "Iosevka"
            [shortcuts]
            app.quit = "<Control><Shift>q"
            "#,
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config.scale, 0.8);
        assert_eq!(loaded.config.opacity, 0.6);
        assert_eq!(loaded.config.font.as_deref(), Some("Fira Sans"));
        assert_eq!(loaded.config.editor_font.as_deref(), Some("Iosevka"));
        assert_eq!(
            loaded.config.shortcut("app.quit"),
            Some("<Control><Shift>q")
        );
        assert_eq!(loaded.config.shortcut("window.new"), Some("<Control>n"));
    }

    #[test]
    fn integers_are_numbers_and_the_bounds_are_inclusive() {
        let loaded = parse("scale = 1\nopacity = 1\n");
        assert_eq!(loaded.config.scale, 1.0);
        assert_eq!(loaded.config.opacity, 1.0);
        let loaded = parse("scale = 0.5\nopacity = 0.5\n");
        assert_eq!(loaded.config.scale, 0.5);
        assert_eq!(loaded.config.opacity, 0.5);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn out_of_range_values_fall_back_and_warn() {
        for (text, key) in [
            ("scale = 1.5", "scale"),
            ("scale = 0.2", "scale"),
            ("opacity = 2", "opacity"),
            ("opacity = 0.1", "opacity"),
        ] {
            let loaded = parse(text);
            assert_eq!(loaded.warnings.len(), 1, "{text}: {:?}", loaded.warnings);
            assert!(loaded.warnings[0].contains(key), "{:?}", loaded.warnings);
            assert_eq!(loaded.config.scale, DEFAULT_SCALE);
            assert_eq!(loaded.config.opacity, DEFAULT_OPACITY);
        }
    }

    #[test]
    fn a_wrong_type_falls_back_and_warns() {
        let loaded = parse("scale = \"big\"\nopacity = true\nfont = 3\n");
        assert_eq!(loaded.warnings.len(), 3, "{:?}", loaded.warnings);
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn an_empty_font_means_follow_the_desktop() {
        let loaded = parse("font = \"  \"\neditor_font = \"\"\n");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(loaded.config.font.is_none());
        assert!(loaded.config.editor_font.is_none());
    }

    #[test]
    fn bad_shortcuts_are_dropped_and_warned() {
        let loaded = parse(
            r#"
            [shortcuts]
            app.quit = ""
            window.new = 7
            app.unknown = "<Control>u"
            view.scale-reset = "<Control>0"
            "#,
        );
        assert_eq!(loaded.warnings.len(), 3, "{:?}", loaded.warnings);
        assert_eq!(loaded.config.shortcuts.len(), 1);
        assert_eq!(
            loaded
                .config
                .shortcuts
                .get("view.scale-reset")
                .map(String::as_str),
            Some("<Control>0")
        );
    }

    #[test]
    fn unknown_keys_and_broken_toml_do_not_stop_the_app() {
        let loaded = parse("colour = \"red\"\n");
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("colour"));

        let loaded = parse("scale = [1.0");
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.warnings.len(), 1);
    }

    #[test]
    fn the_path_follows_xdg_config_home() {
        // The environment is process-wide, so only check the shape the
        // function promises for the current environment.
        let path = default_path().expect("a config path");
        assert!(path.ends_with("gimbal-text/config.toml"), "{path:?}");
    }

    #[test]
    fn writing_the_scale_keeps_the_rest_of_the_file() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-write-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# Kyle's notes\nopacity = 0.7\n\n[shortcuts]\napp.quit = \"<Control>q\"\n",
        )
        .unwrap();
        write_scale(&path, 0.8).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's notes"), "{text}");
        assert!(text.contains("opacity = 0.7"), "{text}");
        assert!(
            text.contains("[shortcuts]") && text.contains("app.quit"),
            "{text}"
        );
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.scale, 0.8);
        assert_eq!(loaded.config.opacity, 0.7);
        assert!(!dir.join("config.toml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_creates_a_missing_folder_and_a_fresh_file() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-new-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("gimbal-text/config.toml");
        write_scale(&path, 0.6).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim(), "scale = 0.6", "{text}");
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.scale, 0.6);
        assert_eq!(loaded.config.opacity, DEFAULT_OPACITY);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_leaves_invalid_toml_byte_identical_and_fails() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-invalid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A hand-editing typo: an unterminated array.
        let original = "# Kyle's notes\nopacity = 0.7\nscale = [0.8\n";
        std::fs::write(&path, original).unwrap();
        assert!(write_scale(&path, 0.9).is_err());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, original);
        assert!(!dir.join("config.toml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
