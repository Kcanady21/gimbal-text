// SPDX-License-Identifier: GPL-3.0-or-later
//! The config file, `$XDG_CONFIG_HOME/gimbal-text/config.toml`.
//!
//! Values are read once at start. Anything invalid is replaced by its
//! default and reported to the caller in [`Loaded::warnings`], which the UI
//! logs: the app never fails to start because of config.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use toml_edit::{DocumentMut, Item};

pub const MIN_SCALE: f64 = 0.50;
/// The same cap as Gimbal Files' `MAX_SCALE_HUNDREDTHS = 200`.
pub const MAX_SCALE: f64 = 2.00;
pub const DEFAULT_SCALE: f64 = 1.00;
pub const MIN_OPACITY: f64 = 0.50;
pub const MAX_OPACITY: f64 = 1.00;
pub const DEFAULT_OPACITY: f64 = 0.85;

pub const MIN_EDITOR_ZOOM: f64 = 0.50;
pub const MAX_EDITOR_ZOOM: f64 = 4.00;
pub const DEFAULT_EDITOR_ZOOM: f64 = 1.00;

/// The interface's text multiplier, separate from the interface scale. It
/// changes UI text only, never the editor's own zoom or the non-text sizes.
pub const MIN_UI_TEXT_SIZE: f64 = 0.75;
pub const MAX_UI_TEXT_SIZE: f64 = 2.00;
pub const DEFAULT_UI_TEXT_SIZE: f64 = 1.00;

pub const DEFAULT_TAB_WIDTH: u32 = 4;
pub const MAX_TAB_WIDTH: u32 = 16;

/// The gap between split panes and the split's outer margin, in design pixels.
/// 16 is `gap-m`; 0 makes the panes' outlines touch.
pub const MIN_SPLIT_GAP: u32 = 0;
pub const MAX_SPLIT_GAP: u32 = 48;
pub const DEFAULT_SPLIT_GAP: u32 = 16;
pub const SPLIT_GAP_STEP: u32 = 4;

/// The sidebar's saved width, in design pixels at scale 1.00. The minimum is
/// Gimbal Files' `sidebar-min`; the maximum leaves room for the editor on a
/// normal window.
pub const DEFAULT_SIDEBAR_WIDTH: u32 = 348;
pub const MIN_SIDEBAR_WIDTH: u32 = 300;
pub const MAX_SIDEBAR_WIDTH: u32 = 1200;

/// The `color_scheme` value that means "generate the scheme from the theme".
pub const FOLLOW_DESKTOP: &str = "follow";

/// The two title-bar choices (M2e, copied from Gimbal Files' P2bb):
/// `gimbal` is today's own bar, `desktop` asks the compositor to draw one.
pub const TITLE_BAR_GIMBAL: &str = "gimbal";
pub const TITLE_BAR_DESKTOP: &str = "desktop";
pub const TITLE_BAR_MODES: &[&str] = &[TITLE_BAR_GIMBAL, TITLE_BAR_DESKTOP];
pub const DEFAULT_TITLE_BAR: &str = TITLE_BAR_GIMBAL;

/// Whether a save trims trailing spaces and tabs on every line. The file's
/// `.editorconfig` entry still wins when it has one.
pub const DEFAULT_TRIM_TRAILING_SPACES: bool = false;

/// The values `reading_colors` accepts. `theme` follows the theme and the
/// `color_scheme` choice; `gray` and `paper` force a high-contrast editor
/// scheme with a fixed, opaque background.
pub const READING_THEME: &str = "theme";
pub const READING_GRAY: &str = "gray";
pub const READING_PAPER: &str = "paper";
pub const READING_COLORS: &[&str] = &[READING_THEME, READING_GRAY, READING_PAPER];
/// The completion trigger choices, in Settings order.
pub const COMPLETION_TRIGGERS: &[&str] = &["off", "as-you-type"];
pub const DEFAULT_COMPLETION_TRIGGER: &str = "as-you-type";
pub const DEFAULT_COMPLETION_DELAY: i64 = 150;
pub const MAX_COMPLETION_DELAY: i64 = 2000;
pub const DEFAULT_READING_COLORS: &str = READING_THEME;

/// A `[spelling_files]` entry that turns spell check off for one file type.
pub const SPELLING_OFF: &str = "off";

/// Every action's shortcut until the keybinding editor (M2) writes an entry
/// into `[shortcuts]`. GNOME-style, as Kyle chose on Nov 30.
///
/// A command may take several accelerators: text zoom accepts the main-row
/// `=`/`-` keys, the shifted `+`, and the keypad. `window.new` has no
/// default: Ctrl+N is "new tab", as in GNOME Text Editor.
///
/// The three `view.text-zoom-*` commands own Ctrl+= / Ctrl+− / Ctrl+0. The UI
/// scale commands have no default; `<Control>plus` needs Shift on a US layout.
pub const DEFAULT_SHORTCUTS: &[(&str, &[&str])] = &[
    ("app.quit", &["<Control>q"]),
    ("app.settings", &["<Control>comma"]),
    ("file.open", &["<Control>o"]),
    ("file.save", &["<Control>s"]),
    ("file.save-as", &["<Control><Shift>s"]),
    ("file.save-all", &["<Control><Alt>s"]),
    ("tab.new", &["<Control>t", "<Control>n"]),
    ("tab.close", &["<Control>w"]),
    ("markdown.preview", &["<Control><Shift>m"]),
    ("markdown.render", &["<Control><Shift>v"]),
    ("tab.next", &["<Control>Page_Down"]),
    ("tab.previous", &["<Control>Page_Up"]),
    ("edit.find", &["<Control>f"]),
    ("edit.replace", &["<Control>h"]),
    ("edit.find-next", &["<Control>g"]),
    ("edit.find-previous", &["<Control><Shift>g"]),
    ("edit.find-select-all", &["<Alt>Return"]),
    ("search.quick-open", &["<Control>p"]),
    ("search.find-in-files", &["<Control><Shift>f"]),
    ("search.replace-in-files", &["<Control><Shift>h"]),
    ("search.next-result", &["F8"]),
    ("search.previous-result", &["<Shift>F8"]),
    ("view.goto-line", &["<Control>i"]),
    ("view.sidebar", &["F9"]),
    ("view.focus-sidebar", &["<Control><Shift>e"]),
    ("view.word-wrap", &["<Control><Alt>w"]),
    (
        "view.text-zoom-in",
        &["<Control>equal", "<Control>plus", "<Control>KP_Add"],
    ),
    (
        "view.text-zoom-out",
        &["<Control>minus", "<Control>KP_Subtract"],
    ),
    ("view.text-zoom-reset", &["<Control>0"]),
    ("editor.complete", &["<Control>space"]),
    ("editor.add-cursor-above", &["<Shift><Alt>Up"]),
    ("editor.add-cursor-below", &["<Shift><Alt>Down"]),
    ("editor.add-next-match", &["<Control>d"]),
    ("editor.add-all-matches", &["<Control><Shift>l"]),
    ("editor.remove-last-cursor", &["<Control>u"]),
    ("editor.toggle-block-mode", &["<Control><Shift>b"]),
    ("lsp.goto-definition", &["F12"]),
    ("lsp.find-references", &["<Shift>F12"]),
    ("lsp.rename", &["F2"]),
    ("navigate.back", &["<Control><Alt>minus"]),
    ("navigate.forward", &["<Control><Shift>underscore"]),
    ("editor.format", &["<Control><Shift>i"]),
    ("editor.signature-help", &["<Control><Shift>space"]),
    ("split.focus-previous", &["<Control><Alt>Page_Up"]),
    ("split.focus-next", &["<Control><Alt>Page_Down"]),
    ("split.move-tile-left", &["<Control><Alt><Shift>Left"]),
    ("split.move-tile-right", &["<Control><Alt><Shift>Right"]),
    ("split.move-tile-up", &["<Control><Alt><Shift>Up"]),
    ("split.move-tile-down", &["<Control><Alt><Shift>Down"]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TitleBarMode {
    /// Gimbal Text's own header carries Minimize, Maximize and Close.
    #[default]
    Gimbal,
    /// The compositor draws the bar; Gimbal Text draws no window buttons.
    Desktop,
}

impl TitleBarMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            TITLE_BAR_GIMBAL => Some(Self::Gimbal),
            TITLE_BAR_DESKTOP => Some(Self::Desktop),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gimbal => TITLE_BAR_GIMBAL,
            Self::Desktop => TITLE_BAR_DESKTOP,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The interface scale, 0.50–2.00.
    pub scale: f64,
    /// The interface text multiplier, 0.75–2.00. It multiplies the UI text
    /// tokens after the scale and leaves the editor's own zoom alone.
    pub ui_text_size: f64,
    /// The window opacity, 0.50–1.00.
    pub opacity: f64,
    /// A UI font override; `None` follows the desktop.
    pub font: Option<String>,
    /// An editor font override; `None` follows the desktop's monospace font.
    pub editor_font: Option<String>,
    /// The editor text size multiplier, 0.50–4.00.
    pub editor_zoom: f64,
    pub line_numbers: bool,
    pub highlight_current_line: bool,
    pub highlight_matching_brackets: bool,
    pub auto_indent: bool,
    pub show_whitespace: bool,
    /// `None` means automatic: wrap prose, not code.
    pub word_wrap: Option<bool>,
    pub tab_width: u32,
    pub insert_spaces: bool,
    /// `FOLLOW_DESKTOP`, or the id of an installed GtkSourceView scheme.
    pub color_scheme: String,
    /// `theme`, `gray` or `paper`: the editor's reading colours. `gray` and
    /// `paper` use an opaque, high-contrast editor scheme and ignore
    /// `color_scheme` until this is back on `theme`.
    pub reading_colors: String,
    pub vim_mode: bool,
    /// The master spell-check switch. Per-file-type entries below can still
    /// turn it off (or on) for one language.
    pub spelling: bool,
    /// The default libspelling language code; empty means the provider's
    /// default.
    pub spelling_language: String,
    /// GtkSourceView language id → `SPELLING_OFF` or a libspelling language
    /// code. An absent entry keeps the default: on for plain text and
    /// Markdown, off for code.
    pub spelling_files: BTreeMap<String, String>,
    /// Command name → GTK accelerator strings. Empty means the defaults.
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// `off` or `as-you-type`: whether typing schedules the completion popup.
    pub completion_trigger: String,
    /// The as-you-type pause before the completion popup opens, in ms.
    pub completion_delay: i64,
    /// Offer words from the open documents below the server's completions.
    pub word_completion: bool,
    /// Ask the document's language server to format before saving.
    pub format_on_save: bool,
    /// Whether the project sidebar starts expanded.
    pub sidebar_visible: bool,
    /// The saved sidebar width in design pixels, before the scale setting.
    pub sidebar_width: u32,
    /// Show entries that `.gitignore` hides, dimmed.
    pub show_ignored: bool,
    /// The gap between split panes and the split's outer margin, in design
    /// pixels. 0 makes the panes' outlines touch.
    pub split_gap: u32,
    /// `gimbal` (today's own bar) or `desktop` (the compositor draws it).
    pub title_bar: TitleBarMode,
    /// Restore the last session at start. When off, the app starts with an
    /// empty window; sessions still save.
    pub restore_session: bool,
    /// Trim trailing spaces and tabs on save. A file's `.editorconfig` entry
    /// wins when it has one.
    pub trim_trailing_spaces: bool,
    /// Make every saved file end in a newline. `None` follows the file.
    pub final_newline: Option<bool>,
    /// Language id → the `[lsp.<language>]` overrides. An absent entry uses
    /// the built-in command, or nothing when the built-in program is not on
    /// `PATH`.
    pub lsp: BTreeMap<String, LspOverride>,
}

/// The part of `[lsp.<language>]` a user may write. Every field is optional so
/// one entry can change only `enabled` and leave the built-in command alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LspOverride {
    /// `command = ["…", "…"]`; `None` keeps the built-in command.
    pub command: Option<Vec<String>>,
    /// `enabled = false` turns this language's server off.
    pub enabled: Option<bool>,
    /// `settings = { … }`: sent as `initializationOptions` and returned for
    /// `workspace/configuration`.
    pub settings: Option<Json>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: DEFAULT_SCALE,
            ui_text_size: DEFAULT_UI_TEXT_SIZE,
            opacity: DEFAULT_OPACITY,
            font: None,
            editor_font: None,
            editor_zoom: DEFAULT_EDITOR_ZOOM,
            line_numbers: true,
            highlight_current_line: true,
            highlight_matching_brackets: true,
            auto_indent: true,
            show_whitespace: false,
            word_wrap: None,
            tab_width: DEFAULT_TAB_WIDTH,
            insert_spaces: true,
            color_scheme: FOLLOW_DESKTOP.to_string(),
            reading_colors: DEFAULT_READING_COLORS.to_string(),
            vim_mode: false,
            spelling: true,
            spelling_language: String::new(),
            spelling_files: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            completion_trigger: DEFAULT_COMPLETION_TRIGGER.to_string(),
            completion_delay: DEFAULT_COMPLETION_DELAY,
            word_completion: true,
            format_on_save: false,
            sidebar_visible: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            show_ignored: false,
            split_gap: DEFAULT_SPLIT_GAP,
            title_bar: TitleBarMode::Gimbal,
            restore_session: true,
            trim_trailing_spaces: DEFAULT_TRIM_TRAILING_SPACES,
            final_newline: None,
            lsp: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Every accelerator for `command`: the config's list, else the defaults.
    /// An empty list in the config means "no shortcut"; that is how the
    /// keybinding editor records a removed key without its default returning.
    pub fn accelerators(&self, command: &str) -> Vec<String> {
        self.shortcuts.get(command).cloned().unwrap_or_else(|| {
            default_shortcuts(command)
                .iter()
                .map(|s| s.to_string())
                .collect()
        })
    }

    /// The accelerator to show in a menu: the first one.
    pub fn accelerator(&self, command: &str) -> Option<String> {
        self.accelerators(command).into_iter().next()
    }

    /// The shortcut for `command`, kept for callers that only want one.
    pub fn shortcut(&self, command: &str) -> Option<String> {
        self.accelerator(command)
    }

    /// Whether spell check runs for a file type. Plain text and Markdown are
    /// on by default; code is off until the user turns it on, because the
    /// checker only sees comments and strings there.
    pub fn spelling_enabled_for(&self, language_id: Option<&str>) -> bool {
        if !self.spelling {
            return false;
        }
        // An untitled buffer is plain text; share the `text` entry so the
        // menu toggle applies to saved `.txt` files too.
        let key = language_id.unwrap_or("text");
        match self.spelling_files.get(key) {
            Some(value) => !value.eq_ignore_ascii_case(SPELLING_OFF),
            None => matches!(language_id, None | Some("text") | Some("markdown")),
        }
    }

    /// The language libspelling should use for a file type: its configured
    /// entry, else the default, else the provider's own default.
    pub fn spelling_language_for(&self, language_id: Option<&str>) -> Option<String> {
        let key = language_id.unwrap_or("text");
        if let Some(value) = self.spelling_files.get(key)
            && !value.eq_ignore_ascii_case(SPELLING_OFF)
            && !value.is_empty()
        {
            return Some(value.clone());
        }
        (!self.spelling_language.is_empty()).then(|| self.spelling_language.clone())
    }
}

pub fn default_shortcuts(command: &str) -> &'static [&'static str] {
    DEFAULT_SHORTCUTS
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, shortcuts)| *shortcuts)
        .unwrap_or(&[])
}

pub fn default_shortcut(command: &str) -> Option<&'static str> {
    default_shortcuts(command).first().copied()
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
            "ui_text_size" => {
                loaded.config.ui_text_size = number(
                    key,
                    item,
                    MIN_UI_TEXT_SIZE,
                    MAX_UI_TEXT_SIZE,
                    DEFAULT_UI_TEXT_SIZE,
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
            "editor_zoom" => {
                loaded.config.editor_zoom = number(
                    key,
                    item,
                    MIN_EDITOR_ZOOM,
                    MAX_EDITOR_ZOOM,
                    DEFAULT_EDITOR_ZOOM,
                    &mut loaded.warnings,
                );
            }
            "line_numbers" => {
                loaded.config.line_numbers = boolean(key, item, true, &mut loaded.warnings);
            }
            "highlight_current_line" => {
                loaded.config.highlight_current_line =
                    boolean(key, item, true, &mut loaded.warnings);
            }
            "highlight_matching_brackets" => {
                loaded.config.highlight_matching_brackets =
                    boolean(key, item, true, &mut loaded.warnings);
            }
            "auto_indent" => {
                loaded.config.auto_indent = boolean(key, item, true, &mut loaded.warnings);
            }
            "show_whitespace" => {
                loaded.config.show_whitespace = boolean(key, item, false, &mut loaded.warnings);
            }
            "word_wrap" => {
                loaded.config.word_wrap = word_wrap(key, item, &mut loaded.warnings);
            }
            "tab_width" => {
                loaded.config.tab_width = count(
                    key,
                    item,
                    1,
                    MAX_TAB_WIDTH,
                    DEFAULT_TAB_WIDTH,
                    &mut loaded.warnings,
                );
            }
            "insert_spaces" => {
                loaded.config.insert_spaces = boolean(key, item, true, &mut loaded.warnings);
            }
            "color_scheme" => {
                loaded.config.color_scheme =
                    choice(key, item, FOLLOW_DESKTOP, &mut loaded.warnings);
            }
            "reading_colors" => {
                loaded.config.reading_colors = one_of(
                    key,
                    item,
                    READING_COLORS,
                    DEFAULT_READING_COLORS,
                    &mut loaded.warnings,
                );
            }
            "vim_mode" => {
                loaded.config.vim_mode = boolean(key, item, false, &mut loaded.warnings);
            }
            "spelling" => {
                loaded.config.spelling = boolean(key, item, true, &mut loaded.warnings);
            }
            "spelling_language" => {
                loaded.config.spelling_language = plain_string(key, item, &mut loaded.warnings);
            }
            "spelling_files" => {
                spelling_files(
                    item,
                    &mut loaded.config.spelling_files,
                    &mut loaded.warnings,
                );
            }
            "shortcuts" => shortcuts(item, &mut loaded.config.shortcuts, &mut loaded.warnings),
            "completion_trigger" => {
                loaded.config.completion_trigger = one_of(
                    key,
                    item,
                    COMPLETION_TRIGGERS,
                    DEFAULT_COMPLETION_TRIGGER,
                    &mut loaded.warnings,
                );
            }
            "completion_delay" => {
                loaded.config.completion_delay = number(
                    key,
                    item,
                    0.0,
                    MAX_COMPLETION_DELAY as f64,
                    DEFAULT_COMPLETION_DELAY as f64,
                    &mut loaded.warnings,
                ) as i64;
            }
            "format_on_save" => {
                loaded.config.format_on_save = boolean(key, item, false, &mut loaded.warnings);
            }
            "word_completion" => {
                loaded.config.word_completion = boolean(key, item, true, &mut loaded.warnings);
            }
            "sidebar_visible" => {
                loaded.config.sidebar_visible = boolean(key, item, true, &mut loaded.warnings);
            }
            "sidebar_width" => {
                loaded.config.sidebar_width = count(
                    key,
                    item,
                    MIN_SIDEBAR_WIDTH,
                    MAX_SIDEBAR_WIDTH,
                    DEFAULT_SIDEBAR_WIDTH,
                    &mut loaded.warnings,
                );
            }
            "show_ignored" => {
                loaded.config.show_ignored = boolean(key, item, false, &mut loaded.warnings);
            }
            "split_gap" => {
                loaded.config.split_gap = count(
                    key,
                    item,
                    MIN_SPLIT_GAP,
                    MAX_SPLIT_GAP,
                    DEFAULT_SPLIT_GAP,
                    &mut loaded.warnings,
                );
            }
            "title_bar" => {
                loaded.config.title_bar = title_bar(key, item, &mut loaded.warnings);
            }
            "restore_session" => {
                loaded.config.restore_session = boolean(key, item, true, &mut loaded.warnings);
            }
            "trim_trailing_spaces" => {
                loaded.config.trim_trailing_spaces = boolean(
                    key,
                    item,
                    DEFAULT_TRIM_TRAILING_SPACES,
                    &mut loaded.warnings,
                );
            }
            "final_newline" => {
                loaded.config.final_newline = tri_state(key, item, &mut loaded.warnings);
            }
            "lsp" => lsp_table(item, &mut loaded.config.lsp, &mut loaded.warnings),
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

fn count(
    key: &str,
    item: &Item,
    min: u32,
    max: u32,
    default: u32,
    warnings: &mut Vec<String>,
) -> u32 {
    let Some(value) = item.as_integer() else {
        warnings.push(format!("{key}: expected a whole number, using {default}"));
        return default;
    };
    let Ok(value) = u32::try_from(value) else {
        warnings.push(format!(
            "{key}: {value} is outside {min}–{max}, using {default}"
        ));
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

fn boolean(key: &str, item: &Item, default: bool, warnings: &mut Vec<String>) -> bool {
    match item.as_bool() {
        Some(value) => value,
        None => {
            warnings.push(format!("{key}: expected true or false, using {default}"));
            default
        }
    }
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

fn choice(key: &str, item: &Item, default: &str, warnings: &mut Vec<String>) -> String {
    match item.as_str() {
        Some(text) if !text.trim().is_empty() => text.trim().to_string(),
        Some(_) => {
            warnings.push(format!("{key}: empty, using {default}"));
            default.to_string()
        }
        None => {
            warnings.push(format!("{key}: expected a string, using {default}"));
            default.to_string()
        }
    }
}

/// A string key restricted to a fixed list of values.
fn one_of(
    key: &str,
    item: &Item,
    allowed: &[&str],
    default: &str,
    warnings: &mut Vec<String>,
) -> String {
    let value = match item.as_str() {
        Some(text) => text.trim(),
        None => {
            warnings.push(format!(
                "{key}: expected one of {}, using {default}",
                allowed.join(", ")
            ));
            return default.to_string();
        }
    };
    if allowed.contains(&value) {
        value.to_string()
    } else {
        warnings.push(format!(
            "{key}: {value:?} is not one of {}, using {default}",
            allowed.join(", ")
        ));
        default.to_string()
    }
}

/// A string key whose empty value is meaningful (`spelling_language`).
fn plain_string(key: &str, item: &Item, warnings: &mut Vec<String>) -> String {
    match item.as_str() {
        Some(text) => text.trim().to_string(),
        None => {
            warnings.push(format!("{key}: expected a string, ignored"));
            String::new()
        }
    }
}

/// `[spelling_files]`: a GtkSourceView language id → `off` or a libspelling
/// language code.
fn spelling_files(item: &Item, out: &mut BTreeMap<String, String>, warnings: &mut Vec<String>) {
    let Some(table) = item.as_table_like() else {
        warnings.push("spelling_files: expected a table, ignored".to_string());
        return;
    };
    for (language, item) in table.iter() {
        match item.as_str() {
            Some(value) if !value.trim().is_empty() => {
                out.insert(language.to_string(), value.trim().to_string());
            }
            Some(_) => {
                warnings.push(format!("spelling_files.{language}: empty, ignored"));
            }
            None => {
                warnings.push(format!(
                    "spelling_files.{language}: expected a language code or \"off\", ignored"
                ));
            }
        }
    }
}

/// `auto`, `on` or `off`; `true`/`false` also work for a hand-written file.
/// `None` means automatic.
fn word_wrap(key: &str, item: &Item, warnings: &mut Vec<String>) -> Option<bool> {
    tri_state(key, item, warnings)
}

/// The three-state shape `word_wrap` and `final_newline` share.
fn tri_state(key: &str, item: &Item, warnings: &mut Vec<String>) -> Option<bool> {
    if let Some(value) = item.as_bool() {
        return Some(value);
    }
    if let Some(text) = item.as_str() {
        return match text.trim().to_ascii_lowercase().as_str() {
            "auto" => None,
            "on" | "true" => Some(true),
            "off" | "false" => Some(false),
            _ => {
                warnings.push(format!("{key}: expected auto, on or off, using auto"));
                None
            }
        };
    }
    warnings.push(format!("{key}: expected auto, on or off, using auto"));
    None
}

/// `gimbal` or `desktop`; anything else is `gimbal` with one warning.
fn title_bar(key: &str, item: &Item, warnings: &mut Vec<String>) -> TitleBarMode {
    let Some(text) = item.as_str() else {
        warnings.push(format!(
            "{key}: expected a string, using {DEFAULT_TITLE_BAR}"
        ));
        return TitleBarMode::Gimbal;
    };
    match TitleBarMode::parse(text) {
        Some(mode) => mode,
        None => {
            warnings.push(format!(
                "{key}: {text:?} is not one of {}, using {DEFAULT_TITLE_BAR}",
                TITLE_BAR_MODES.join(", ")
            ));
            TitleBarMode::Gimbal
        }
    }
}

fn shortcuts(item: &Item, out: &mut BTreeMap<String, Vec<String>>, warnings: &mut Vec<String>) {
    let Some(table) = item.as_table_like() else {
        warnings.push("shortcuts: expected a table, ignored".to_string());
        return;
    };
    collect_shortcuts("", table, out, warnings);
}

/// A command name contains dots, which TOML reads as nested tables:
/// `app.quit = "..."` arrives as `app` → `quit`. Join the nesting back with
/// dots so both the quoted (`"app.quit"`) and the natural dotted forms work.
///
/// A value may be one string or an array of strings (M1b's text zoom needs
/// three accelerators).
fn collect_shortcuts(
    prefix: &str,
    table: &dyn toml_edit::TableLike,
    out: &mut BTreeMap<String, Vec<String>>,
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
        let mut values: Vec<String> = Vec::new();
        let mut valid = true;
        if let Some(value) = item.as_str() {
            values.push(value.to_string());
        } else if let Some(array) = item.as_array() {
            for value in array {
                match value.as_str() {
                    Some(value) => values.push(value.to_string()),
                    None => {
                        valid = false;
                        warnings.push(format!("shortcuts.{command}: expected a string, ignored"));
                    }
                }
            }
        } else {
            warnings.push(format!("shortcuts.{command}: expected a string, ignored"));
            continue;
        }
        if !valid {
            // A partly bad list is a hand-editing mistake; keeping half of it
            // would silently change the command's keys.
            continue;
        }
        let values: Vec<String> = values
            .into_iter()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        if values.is_empty() {
            // `command = []` is how the keybinding editor writes "no
            // shortcut"; an absent entry would bring the defaults back.
            if item.as_array().is_some() {
                out.insert(command, Vec::new());
            } else {
                warnings.push(format!("shortcuts.{command}: empty shortcut, ignored"));
            }
            continue;
        }
        if crate::command::spec(&command).is_none() {
            warnings.push(format!("shortcuts.{command}: unknown command, ignored"));
            continue;
        }
        out.insert(command, values);
    }
}

/// Read `[lsp]`. Each language is a table; a bad entry warns and is skipped,
/// so one typo does not lose another language's settings.
fn lsp_table(item: &Item, out: &mut BTreeMap<String, LspOverride>, warnings: &mut Vec<String>) {
    let Some(table) = item.as_table() else {
        warnings.push("lsp: expected a table, ignoring".to_string());
        return;
    };
    for (language, item) in table.iter() {
        let Some(spec) = item.as_table() else {
            warnings.push(format!("lsp.{language}: expected a table, ignoring"));
            continue;
        };
        let mut entry = LspOverride::default();
        let mut good = true;
        for (key, value) in spec.iter() {
            match key {
                "command" => match value.as_array() {
                    Some(array) => {
                        let command: Vec<String> = array
                            .iter()
                            .filter_map(|value| value.as_str().map(str::to_string))
                            .collect();
                        if command.is_empty() || command.len() != array.len() {
                            warnings.push(format!(
                                "lsp.{language}.command: expected a non-empty array of strings, ignoring this language"
                            ));
                            good = false;
                        } else {
                            entry.command = Some(command);
                        }
                    }
                    None => {
                        warnings.push(format!(
                            "lsp.{language}.command: expected an array of strings, ignoring this language"
                        ));
                        good = false;
                    }
                },
                "enabled" => match value.as_bool() {
                    Some(enabled) => entry.enabled = Some(enabled),
                    None => warnings.push(format!(
                        "lsp.{language}.enabled: expected true or false, using the default"
                    )),
                },
                "settings" => match json_value(value) {
                    Some(settings) => entry.settings = Some(settings),
                    None => warnings.push(format!(
                        "lsp.{language}.settings: expected a table or value, ignoring"
                    )),
                },
                other => warnings.push(format!("lsp.{language}.{other}: unknown key, ignored")),
            }
        }
        if good {
            out.insert(language.to_string(), entry);
        }
    }
}

fn json_value(item: &Item) -> Option<Json> {
    if let Some(value) = item.as_value() {
        return json_from_value(value);
    }
    let table = item.as_table()?;
    let mut object = serde_json::Map::new();
    for (key, item) in table.iter() {
        object.insert(key.to_string(), json_value(item)?);
    }
    Some(Json::Object(object))
}

fn json_from_value(value: &toml_edit::Value) -> Option<Json> {
    if let Some(text) = value.as_str() {
        return Some(Json::String(text.to_string()));
    }
    if let Some(number) = value.as_integer() {
        return Some(Json::Number(number.into()));
    }
    if let Some(number) = value.as_float() {
        return serde_json::Number::from_f64(number).map(Json::Number);
    }
    if let Some(flag) = value.as_bool() {
        return Some(Json::Bool(flag));
    }
    if let Some(date) = value.as_datetime() {
        return Some(Json::String(date.to_string()));
    }
    if let Some(array) = value.as_array() {
        let mut items = Vec::with_capacity(array.len());
        for value in array.iter() {
            items.push(json_from_value(value)?);
        }
        return Some(Json::Array(items));
    }
    if let Some(table) = value.as_inline_table() {
        let mut object = serde_json::Map::new();
        for (key, value) in table.iter() {
            object.insert(key.to_string(), json_from_value(value)?);
        }
        return Some(Json::Object(object));
    }
    None
}

/// Write one value back, keeping everything else in the file (including the
/// user's comments). The temporary file and rename keep a torn write from
/// ever being read as config.
///
/// A missing file is started empty. A file that cannot be read, or is not
/// valid TOML, is left untouched and the error returned: overwriting it would
/// lose every other key, and a hand-editing typo must not wipe the config.
pub fn write_key(path: &Path, key: &str, value: toml_edit::Item) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    document[key] = value;
    write_document(path, &document)
}

/// Set one file type's spell-check entry in `[spelling_files]`, keeping the
/// rest of the file and its comments.
pub fn write_spelling_file(path: &Path, language_id: &str, value: &str) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    let table = document
        .as_table_mut()
        .entry("spelling_files")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
    let table = table.as_table_mut().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "spelling_files is not a table",
        )
    })?;
    table.insert(language_id, toml_edit::value(value));
    write_document(path, &document)
}

/// Set one language's `enabled` in `[lsp.<language>]`, keeping every comment
/// and every other key in the file. A language with no entry gets one with
/// only `enabled`, so the built-in command stays in force.
pub fn write_lsp_enabled(path: &Path, language: &str, enabled: bool) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    let lsp = document
        .as_table_mut()
        .entry("lsp")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
    let lsp = lsp.as_table_mut().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "lsp is not a table")
    })?;
    let entry = lsp
        .entry(language)
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
    let entry = entry.as_table_mut().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("lsp.{language} is not a table"),
        )
    })?;
    entry.insert("enabled", toml_edit::value(enabled));
    write_document(path, &document)
}

fn read_document(path: &Path) -> std::io::Result<DocumentMut> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .parse::<DocumentMut>()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(error) => Err(error),
    }
}

fn write_document(path: &Path, document: &DocumentMut) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, document.to_string())?;
    std::fs::rename(&temporary, path)
}

pub fn write_scale(path: &Path, scale: f64) -> std::io::Result<()> {
    write_key(path, "scale", toml_edit::value(scale))
}

pub fn write_ui_text_size(path: &Path, size: f64) -> std::io::Result<()> {
    write_key(path, "ui_text_size", toml_edit::value(size))
}

pub fn write_editor_zoom(path: &Path, zoom: f64) -> std::io::Result<()> {
    write_key(path, "editor_zoom", toml_edit::value(zoom))
}

/// Save the window opacity. The look rounds it to its 0.05 step before this
/// is called; the clamp here is the same one the parser applies.
pub fn write_opacity(path: &Path, opacity: f64) -> std::io::Result<()> {
    let opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
    write_key(path, "opacity", toml_edit::value(opacity))
}

pub fn write_split_gap(path: &Path, gap: u32) -> std::io::Result<()> {
    let gap = gap.clamp(MIN_SPLIT_GAP, MAX_SPLIT_GAP);
    write_key(path, "split_gap", toml_edit::value(i64::from(gap)))
}

pub fn write_bool(path: &Path, key: &str, value: bool) -> std::io::Result<()> {
    write_key(path, key, toml_edit::value(value))
}

pub fn write_string(path: &Path, key: &str, value: &str) -> std::io::Result<()> {
    write_key(path, key, toml_edit::value(value))
}

/// Save the dragged sidebar width. It is a whole number of design pixels, not
/// the current screen width, so the scale setting can change later.
pub fn write_sidebar_width(path: &Path, width: u32) -> std::io::Result<()> {
    let width = width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
    write_key(path, "sidebar_width", toml_edit::value(i64::from(width)))
}

/// Write `auto`, `on` or `off`, the same three values the parser accepts.
pub fn write_word_wrap(path: &Path, value: Option<bool>) -> std::io::Result<()> {
    write_tri_state(path, "word_wrap", value)
}

/// Write `auto`, `on` or `off` for `key`.
pub fn write_tri_state(path: &Path, key: &str, value: Option<bool>) -> std::io::Result<()> {
    let text = match value {
        None => "auto",
        Some(true) => "on",
        Some(false) => "off",
    };
    write_string(path, key, text)
}

pub fn write_title_bar(path: &Path, mode: TitleBarMode) -> std::io::Result<()> {
    write_string(path, "title_bar", mode.as_str())
}

/// Write or clear one font override. `None` writes no key at all, so
/// "Desktop default" leaves the file as if the user never set it.
pub fn write_font(path: &Path, key: &str, font: Option<&str>) -> std::io::Result<()> {
    match font {
        Some(font) if !font.trim().is_empty() => write_string(path, key, font.trim()),
        _ => remove_key(path, key),
    }
}

/// Remove one top-level key, keeping everything else and its comments.
pub fn remove_key(path: &Path, key: &str) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    document.as_table_mut().remove(key);
    write_document(path, &document)
}

/// Replace the whole `[shortcuts]` table with `shortcuts`: command name →
/// accelerators. A command missing from the map has no entry, so its defaults
/// apply again; an entry with an empty list is written as `[]` and means "no
/// shortcut".
///
/// Every other key and its comments are kept. An entry is updated in place,
/// so its own comment and the comments above it survive; the nested
/// `[shortcuts.app]` dotted form a hand-written file may use is kept too. A
/// command with no entry yet is added as one quoted key.
pub fn write_shortcuts(
    path: &Path,
    shortcuts: &BTreeMap<String, Vec<String>>,
) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    if shortcuts.is_empty() {
        document.as_table_mut().remove("shortcuts");
        return write_document(path, &document);
    }

    if document.get("shortcuts").is_none() {
        document["shortcuts"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let Some(table) = document
        .get_mut("shortcuts")
        .and_then(toml_edit::Item::as_table_mut)
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "shortcuts is not a table",
        ));
    };

    for (command, accelerators) in shortcuts {
        write_one_shortcut(table, command, accelerators);
    }
    let mut existing = Vec::new();
    collect_shortcut_paths("", table, &mut existing);
    for command in existing {
        if !shortcuts.contains_key(&command) {
            remove_shortcut_path(table, &command);
        }
    }
    prune_empty_tables(table);
    write_document(path, &document)
}

/// Set one command's entry. An empty list is written as `[]`: an absent entry
/// would mean "use the defaults" and bring a removed key back.
fn write_one_shortcut(table: &mut toml_edit::Table, command: &str, accelerators: &[String]) {
    if let Some(item) = shortcut_item_mut(table, command) {
        if shortcut_values(item) == accelerators {
            return;
        }
        let decor = item
            .as_value()
            .map(|value| value.decor().clone())
            .unwrap_or_default();
        let mut value = toml_edit::Value::Array(shortcut_array(accelerators));
        *value.decor_mut() = decor;
        *item = toml_edit::Item::Value(value);
        return;
    }
    table.insert(
        command,
        toml_edit::Item::Value(toml_edit::Value::Array(shortcut_array(accelerators))),
    );
}

fn shortcut_array(accelerators: &[String]) -> toml_edit::Array {
    let mut array = toml_edit::Array::new();
    for accelerator in accelerators {
        array.push(accelerator.as_str());
    }
    array
}

/// Find a dotted command inside the table: `app.quit` is either the key
/// `"app.quit"` or the nested `app` → `quit` a hand-written file may use.
fn shortcut_item_mut<'a>(table: &'a mut toml_edit::Table, command: &str) -> Option<&'a mut Item> {
    if table.contains_key(command) {
        return table.get_mut(command);
    }
    let (head, rest) = command.split_once('.')?;
    match table.get_mut(head)? {
        Item::Table(nested) => shortcut_item_mut(nested, rest),
        _ => None,
    }
}

fn remove_shortcut_path(table: &mut toml_edit::Table, command: &str) -> bool {
    if table.remove(command).is_some() {
        return true;
    }
    let Some((head, rest)) = command.split_once('.') else {
        return false;
    };
    let Some(Item::Table(nested)) = table.get_mut(head) else {
        return false;
    };
    remove_shortcut_path(nested, rest)
}

/// A nested table left empty by a removal would render as `[shortcuts.app]`
/// with nothing in it; drop it.
fn prune_empty_tables(table: &mut toml_edit::Table) {
    let empty: Vec<String> = table
        .iter()
        .filter(|(_, item)| item.as_table().is_some_and(|table| table.is_empty()))
        .map(|(key, _)| key.to_string())
        .collect();
    for key in empty {
        table.remove(&key);
    }
}

fn collect_shortcut_paths(prefix: &str, table: &toml_edit::Table, out: &mut Vec<String>) {
    for (key, item) in table.iter() {
        let command = if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}.{key}")
        };
        match item {
            Item::Table(nested) => collect_shortcut_paths(&command, nested, out),
            _ => out.push(command),
        }
    }
}

fn shortcut_values(item: &Item) -> Vec<String> {
    let mut values = Vec::new();
    if let Some(value) = item.as_str() {
        values.push(value.trim().to_string());
    } else if let Some(array) = item.as_array() {
        for value in array {
            if let Some(value) = value.as_str() {
                values.push(value.trim().to_string());
            }
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_briefs_values() {
        let config = Config::default();
        assert_eq!(config.scale, 1.00);
        assert_eq!(config.ui_text_size, 1.00);
        assert_eq!(config.opacity, 0.85);
        assert!(config.font.is_none());
        assert!(config.editor_font.is_none());
        assert_eq!(config.editor_zoom, 1.00);
        assert!(config.line_numbers);
        assert!(config.highlight_current_line);
        assert!(config.highlight_matching_brackets);
        assert!(config.auto_indent);
        assert!(!config.show_whitespace);
        assert_eq!(config.word_wrap, None);
        assert_eq!(config.tab_width, 4);
        assert!(config.insert_spaces);
        assert_eq!(config.color_scheme, FOLLOW_DESKTOP);
        assert_eq!(config.reading_colors, READING_THEME);
        assert!(!config.vim_mode);
        assert!(config.spelling);
        assert!(config.spelling_language.is_empty());
        assert!(config.spelling_files.is_empty());
        assert!(config.shortcuts.is_empty());
        assert!(config.sidebar_visible);
        assert_eq!(config.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert!(!config.show_ignored);
        assert_eq!(config.split_gap, DEFAULT_SPLIT_GAP);
        assert_eq!(config.title_bar, TitleBarMode::Gimbal);
        assert!(config.restore_session);
        assert!(!config.trim_trailing_spaces);
        assert_eq!(config.final_newline, None);
        assert_eq!(
            config.accelerator("app.settings").as_deref(),
            Some("<Control>comma")
        );
        assert_eq!(
            config.accelerator("app.quit").as_deref(),
            Some("<Control>q")
        );
    }

    // The editor's text zoom in M1b owns Ctrl+= / Ctrl+− / Ctrl+0. Those
    // accelerators may belong only to the three view.text-zoom-* commands.
    #[test]
    fn no_default_shortcut_takes_the_text_zoom_keys() {
        const M1B_KEYS: [&str; 4] = [
            "<Control>plus",
            "<Control>equal",
            "<Control>minus",
            "<Control>0",
        ];
        const ZOOM: [&str; 3] = [
            "view.text-zoom-in",
            "view.text-zoom-out",
            "view.text-zoom-reset",
        ];
        for (command, shortcuts) in DEFAULT_SHORTCUTS {
            for shortcut in *shortcuts {
                if M1B_KEYS.contains(shortcut) {
                    assert!(
                        ZOOM.contains(command),
                        "{command} takes {shortcut}, which only text zoom may use"
                    );
                }
            }
        }
        for command in ZOOM {
            assert!(
                default_shortcuts(command)
                    .iter()
                    .any(|shortcut| M1B_KEYS.contains(shortcut)),
                "{command} has no text-zoom accelerator"
            );
        }
    }

    #[test]
    fn the_m4a_defaults_are_the_briefs_values() {
        assert_eq!(default_shortcuts("navigate.back"), ["<Control><Alt>minus"]);
        assert_eq!(
            default_shortcuts("navigate.forward"),
            ["<Control><Shift>underscore"]
        );
        assert_eq!(default_shortcuts("view.word-wrap"), ["<Control><Alt>w"]);
        assert_eq!(
            default_shortcuts("split.focus-previous"),
            ["<Control><Alt>Page_Up"]
        );
        assert_eq!(
            default_shortcuts("split.focus-next"),
            ["<Control><Alt>Page_Down"]
        );
        for command in [
            "split.focus-left",
            "split.focus-right",
            "split.focus-up",
            "split.focus-down",
        ] {
            assert!(
                default_shortcuts(command).is_empty(),
                "{command} must have no default key"
            );
        }
    }

    #[test]
    fn the_new_navigation_keys_do_not_take_text_zoom() {
        for command in ["navigate.back", "navigate.forward"] {
            for accelerator in default_shortcuts(command) {
                assert!(
                    !crate::desktop_keys::same_shortcut(accelerator, "<Control>minus"),
                    "{command} would trigger text zoom out"
                );
            }
        }
    }

    #[test]
    fn a_user_override_is_kept_and_the_rest_take_the_new_defaults() {
        let loaded = parse("[shortcuts]\nnavigate.back = [\"<Alt>Left\"]\n");
        assert_eq!(loaded.config.accelerators("navigate.back"), ["<Alt>Left"]);
        assert_eq!(
            loaded.config.accelerators("navigate.forward"),
            ["<Control><Shift>underscore"],
            "an absent entry still takes the new default"
        );
    }

    #[test]
    fn the_sidebar_shortcuts_are_free_and_unique() {
        let mut owner: std::collections::BTreeMap<String, &str> = std::collections::BTreeMap::new();
        for (command, shortcuts) in DEFAULT_SHORTCUTS {
            for shortcut in *shortcuts {
                let key = shortcut.to_ascii_lowercase();
                if let Some(earlier) = owner.insert(key.clone(), command) {
                    panic!("{key} is both {earlier}'s and {command}'s");
                }
            }
        }
        assert_eq!(owner.get("f9"), Some(&"view.sidebar"));
        assert_eq!(owner.get("<control><shift>e"), Some(&"view.focus-sidebar"));
        assert_eq!(owner.get("<control>p"), Some(&"search.quick-open"));
        assert_eq!(
            owner.get("<control><shift>f"),
            Some(&"search.find-in-files")
        );
        assert_eq!(owner.get("f8"), Some(&"search.next-result"));
        assert_eq!(owner.get("<shift>f8"), Some(&"search.previous-result"));
        assert_eq!(owner.get("<control><alt>w"), Some(&"view.word-wrap"));
        assert_eq!(
            owner.get("<control><shift>h"),
            Some(&"search.replace-in-files")
        );
        assert_eq!(owner.get("<control><alt>s"), Some(&"file.save-all"));
    }

    #[test]
    fn format_on_save_is_opt_in_and_code_actions_have_defaults() {
        assert!(!parse("").config.format_on_save);
        assert!(parse("format_on_save = true").config.format_on_save);
        let config = Config::default();
        for (command, accelerator) in [
            ("lsp.goto-definition", "F12"),
            ("lsp.find-references", "<Shift>F12"),
            ("lsp.rename", "F2"),
            ("navigate.back", "<Control><Alt>minus"),
            ("navigate.forward", "<Control><Shift>underscore"),
            ("editor.format", "<Control><Shift>i"),
        ] {
            assert_eq!(config.accelerator(command).as_deref(), Some(accelerator));
        }
    }

    #[test]
    fn text_zoom_takes_every_documented_accelerator() {
        assert_eq!(
            default_shortcuts("view.text-zoom-in"),
            ["<Control>equal", "<Control>plus", "<Control>KP_Add"]
        );
        assert_eq!(
            default_shortcuts("view.text-zoom-out"),
            ["<Control>minus", "<Control>KP_Subtract"]
        );
        assert_eq!(default_shortcuts("view.text-zoom-reset"), ["<Control>0"]);
        assert!(default_shortcuts("window.new").is_empty());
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
            ui_text_size = 1.25
            opacity = 0.6
            font = "Fira Sans"
            editor_font = "Iosevka"
            editor_zoom = 1.5
            line_numbers = false
            highlight_current_line = false
            highlight_matching_brackets = false
            auto_indent = false
            show_whitespace = true
            word_wrap = "on"
            tab_width = 8
            insert_spaces = false
            color_scheme = "Adwaita-dark"
            reading_colors = "paper"
            vim_mode = true
            spelling = true
            spelling_language = "en_GB"
            sidebar_visible = false
            sidebar_width = 420
            show_ignored = true
            split_gap = 48
            title_bar = "desktop"
            restore_session = false
            trim_trailing_spaces = true
            final_newline = "on"
            [spelling_files]
            markdown = "en_US"
            rust = "off"
            [shortcuts]
            app.quit = "<Control><Shift>q"
            tab.new = ["<Control>t", "<Control>j"]
            "#,
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config.scale, 0.8);
        assert_eq!(loaded.config.ui_text_size, 1.25);
        assert_eq!(loaded.config.opacity, 0.6);
        assert_eq!(loaded.config.font.as_deref(), Some("Fira Sans"));
        assert_eq!(loaded.config.editor_font.as_deref(), Some("Iosevka"));
        assert_eq!(loaded.config.editor_zoom, 1.5);
        assert!(!loaded.config.line_numbers);
        assert!(!loaded.config.highlight_current_line);
        assert!(!loaded.config.highlight_matching_brackets);
        assert!(!loaded.config.auto_indent);
        assert!(loaded.config.show_whitespace);
        assert_eq!(loaded.config.word_wrap, Some(true));
        assert_eq!(loaded.config.tab_width, 8);
        assert!(!loaded.config.insert_spaces);
        assert_eq!(loaded.config.color_scheme, "Adwaita-dark");
        assert_eq!(loaded.config.reading_colors, READING_PAPER);
        assert!(loaded.config.vim_mode);
        assert!(loaded.config.spelling);
        assert_eq!(loaded.config.spelling_language, "en_GB");
        assert!(!loaded.config.sidebar_visible);
        assert_eq!(loaded.config.sidebar_width, 420);
        assert!(loaded.config.show_ignored);
        assert_eq!(loaded.config.split_gap, 48);
        assert_eq!(loaded.config.title_bar, TitleBarMode::Desktop);
        assert!(!loaded.config.restore_session);
        assert!(loaded.config.trim_trailing_spaces);
        assert_eq!(loaded.config.final_newline, Some(true));
        assert_eq!(
            loaded
                .config
                .spelling_files
                .get("markdown")
                .map(String::as_str),
            Some("en_US")
        );
        assert_eq!(
            loaded.config.spelling_files.get("rust").map(String::as_str),
            Some("off")
        );
        assert_eq!(
            loaded.config.accelerator("app.quit").as_deref(),
            Some("<Control><Shift>q")
        );
        assert_eq!(
            loaded.config.accelerators("tab.new"),
            ["<Control>t", "<Control>j"]
        );
        assert_eq!(
            loaded.config.accelerator("tab.close").as_deref(),
            Some("<Control>w")
        );
    }

    #[test]
    fn integers_are_numbers_and_the_bounds_are_inclusive() {
        let loaded = parse("scale = 1\nopacity = 1\nui_text_size = 1\n");
        assert_eq!(loaded.config.scale, 1.0);
        assert_eq!(loaded.config.opacity, 1.0);
        assert_eq!(loaded.config.ui_text_size, 1.0);
        let loaded = parse("scale = 0.5\nopacity = 0.5\nui_text_size = 0.75\n");
        assert_eq!(loaded.config.scale, 0.5);
        assert_eq!(loaded.config.opacity, 0.5);
        assert_eq!(loaded.config.ui_text_size, 0.75);
        let loaded = parse("scale = 2\nui_text_size = 2\n");
        assert_eq!(loaded.config.scale, 2.0);
        assert_eq!(loaded.config.ui_text_size, 2.0);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn reading_colors_accepts_the_three_values_and_refuses_others() {
        for value in READING_COLORS {
            let loaded = parse(&format!("reading_colors = \"{value}\""));
            assert!(loaded.warnings.is_empty(), "{value}: {:?}", loaded.warnings);
            assert_eq!(loaded.config.reading_colors, *value);
        }
        let loaded = parse("reading_colors = \"sepia\"");
        assert_eq!(loaded.config.reading_colors, READING_THEME);
        assert!(
            loaded.warnings.iter().any(|w| w.contains("reading_colors")),
            "{:?}",
            loaded.warnings
        );
        let loaded = parse("reading_colors = 1");
        assert_eq!(loaded.config.reading_colors, READING_THEME);
        assert!(
            loaded.warnings.iter().any(|w| w.contains("reading_colors")),
            "{:?}",
            loaded.warnings
        );
    }

    #[test]
    fn out_of_range_values_fall_back_and_warn() {
        for (text, key) in [
            ("scale = 2.5", "scale"),
            ("scale = 0.2", "scale"),
            ("ui_text_size = 2.5", "ui_text_size"),
            ("ui_text_size = 0.5", "ui_text_size"),
            ("opacity = 2", "opacity"),
            ("opacity = 0.1", "opacity"),
            ("editor_zoom = 0.1", "editor_zoom"),
            ("editor_zoom = 9", "editor_zoom"),
            ("tab_width = 0", "tab_width"),
            ("tab_width = 99", "tab_width"),
            ("sidebar_width = 10", "sidebar_width"),
            ("sidebar_width = 9999", "sidebar_width"),
            ("split_gap = -1", "split_gap"),
            ("split_gap = 49", "split_gap"),
        ] {
            let loaded = parse(text);
            assert_eq!(loaded.warnings.len(), 1, "{text}: {:?}", loaded.warnings);
            assert!(loaded.warnings[0].contains(key), "{:?}", loaded.warnings);
            let defaults = Config::default();
            assert_eq!(loaded.config.scale, defaults.scale);
            assert_eq!(loaded.config.opacity, defaults.opacity);
            assert_eq!(loaded.config.ui_text_size, defaults.ui_text_size);
            assert_eq!(loaded.config.editor_zoom, defaults.editor_zoom);
            assert_eq!(loaded.config.tab_width, defaults.tab_width);
            assert_eq!(loaded.config.sidebar_width, defaults.sidebar_width);
            assert_eq!(loaded.config.split_gap, defaults.split_gap);
        }
    }

    #[test]
    fn split_gap_accepts_0_16_and_48_and_clamps_no_further() {
        for gap in [0, 16, 48] {
            let loaded = parse(&format!("split_gap = {gap}"));
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            assert_eq!(loaded.config.split_gap, gap);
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
    fn word_wrap_accepts_every_form() {
        for (text, expected) in [
            ("word_wrap = \"auto\"", None),
            ("word_wrap = \"on\"", Some(true)),
            ("word_wrap = \"off\"", Some(false)),
            ("word_wrap = true", Some(true)),
            ("word_wrap = false", Some(false)),
        ] {
            let loaded = parse(text);
            assert!(loaded.warnings.is_empty(), "{text}: {:?}", loaded.warnings);
            assert_eq!(loaded.config.word_wrap, expected, "{text}");
        }
        let loaded = parse("word_wrap = 7");
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert_eq!(loaded.config.word_wrap, None);
    }

    #[test]
    fn final_newline_uses_the_same_three_values_as_word_wrap() {
        for (text, expected) in [
            ("final_newline = \"auto\"", None),
            ("final_newline = \"on\"", Some(true)),
            ("final_newline = \"off\"", Some(false)),
            ("final_newline = true", Some(true)),
            ("final_newline = false", Some(false)),
        ] {
            let loaded = parse(text);
            assert!(loaded.warnings.is_empty(), "{text}: {:?}", loaded.warnings);
            assert_eq!(loaded.config.final_newline, expected, "{text}");
        }
        let loaded = parse("final_newline = 7");
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert_eq!(loaded.config.final_newline, None);
    }

    #[test]
    fn title_bar_round_trips_and_an_unknown_value_falls_back_to_gimbal() {
        for mode in [TitleBarMode::Gimbal, TitleBarMode::Desktop] {
            let loaded = parse(&format!("title_bar = \"{}\"", mode.as_str()));
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            assert_eq!(loaded.config.title_bar, mode);
            assert_eq!(TitleBarMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(TitleBarMode::parse("Mango"), None);
        assert_eq!(TitleBarMode::default(), TitleBarMode::Gimbal);
        let loaded = parse("title_bar = \"mango\"");
        assert_eq!(loaded.config.title_bar, TitleBarMode::Gimbal);
        assert!(
            loaded.warnings.iter().any(|w| w.contains("title_bar")),
            "{:?}",
            loaded.warnings
        );
    }

    #[test]
    fn restore_session_defaults_on_and_can_be_turned_off() {
        assert!(Config::default().restore_session);
        let loaded = parse("restore_session = false");
        assert!(loaded.warnings.is_empty());
        assert!(!loaded.config.restore_session);
        let loaded = parse("restore_session = \"no\"");
        assert!(loaded.config.restore_session);
        assert_eq!(loaded.warnings.len(), 1);
    }

    #[test]
    fn the_new_settings_are_written_back_with_the_rest_of_the_file_kept() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-m2e-{}-{}",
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
            "# keep me\nscale = 1.0\ntitle_bar = \"gimbal\"\nfont = \"Fira Sans\"\n",
        )
        .unwrap();
        write_title_bar(&path, TitleBarMode::Desktop).unwrap();
        write_bool(&path, "restore_session", false).unwrap();
        write_bool(&path, "trim_trailing_spaces", true).unwrap();
        write_tri_state(&path, "final_newline", Some(false)).unwrap();
        write_font(&path, "font", None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"), "{text}");
        assert!(text.contains("title_bar = \"desktop\""), "{text}");
        assert!(text.contains("restore_session = false"), "{text}");
        assert!(text.contains("trim_trailing_spaces = true"), "{text}");
        assert!(text.contains("final_newline = \"off\""), "{text}");
        assert!(!text.contains("font"), "{text}");
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.title_bar, TitleBarMode::Desktop);
        assert!(!loaded.config.restore_session);
        assert!(loaded.config.trim_trailing_spaces);
        assert_eq!(loaded.config.final_newline, Some(false));
        assert!(loaded.config.font.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_shortcuts_keeps_the_other_comments_and_unchanged_entries() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-shortcuts-{}-{}",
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
            "# Kyle's keys\nscale = 1.0\n\n# my table\n[shortcuts]\n\
             # keep this row\napp.quit = [\"<Control>q\"]\ntab.new = [\"<Control>t\"]\n",
        )
        .unwrap();
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert("app.quit".to_string(), vec!["<Control>q".to_string()]);
        shortcuts.insert(
            "tab.new".to_string(),
            vec!["<Control>t".to_string(), "<Control>j".to_string()],
        );
        shortcuts.insert(
            "file.save".to_string(),
            vec!["<Control><Shift>s".to_string()],
        );
        write_shortcuts(&path, &shortcuts).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's keys"), "{text}");
        assert!(text.contains("# my table"), "{text}");
        assert!(text.contains("# keep this row"), "{text}");
        assert!(text.contains("tab.new"), "{text}");
        assert!(text.contains("<Control>j"), "{text}");
        assert!(text.contains("file.save"), "{text}");
        let loaded = load(Some(&path));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(
            loaded.config.accelerators("tab.new"),
            ["<Control>t", "<Control>j"]
        );
        assert_eq!(
            loaded.config.accelerator("file.save").as_deref(),
            Some("<Control><Shift>s")
        );

        // An empty list removes the entry again, so defaults apply.
        let mut reset = shortcuts.clone();
        reset.remove("tab.new");
        write_shortcuts(&path, &reset).unwrap();
        let loaded = load(Some(&path));
        assert_eq!(
            loaded.config.accelerators("tab.new"),
            ["<Control>t", "<Control>n"]
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's keys"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_explicit_empty_array_means_no_shortcut() {
        let loaded = parse("[shortcuts]\ntab.new = []\n");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(loaded.config.accelerators("tab.new").is_empty());
        assert_eq!(loaded.config.accelerator("tab.new"), None);
        // An absent entry still means the defaults.
        assert_eq!(
            Config::default().accelerators("tab.new"),
            ["<Control>t", "<Control>n"]
        );
    }

    #[test]
    fn writing_an_empty_list_keeps_the_key_with_no_shortcut() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-empty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert("tab.new".to_string(), Vec::new());
        write_shortcuts(&path, &shortcuts).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"tab.new\" = []"), "{text}");
        let loaded = load(Some(&path));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(loaded.config.accelerators("tab.new").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_shortcuts_are_dropped_and_warned() {
        let loaded = parse(
            r#"
            [shortcuts]
            app.quit = ""
            window.new = 7
            app.unknown = "<Control>u"
            tab.new = ["<Control>t", 3]
            view.scale-reset = "<Control>0"
            "#,
        );
        assert_eq!(loaded.warnings.len(), 4, "{:?}", loaded.warnings);
        assert_eq!(loaded.config.shortcuts.len(), 1);
        assert_eq!(
            loaded.config.shortcuts.get("view.scale-reset"),
            Some(&vec!["<Control>0".to_string()])
        );
        // The bad array member is dropped but the good one is kept.
        assert_eq!(
            loaded.config.accelerators("tab.new"),
            ["<Control>t", "<Control>n"]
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
        write_ui_text_size(&path, 1.3).unwrap();
        write_editor_zoom(&path, 1.2).unwrap();
        write_bool(&path, "vim_mode", true).unwrap();
        write_string(&path, "color_scheme", "Adwaita").unwrap();
        write_string(&path, "reading_colors", READING_GRAY).unwrap();
        write_opacity(&path, 0.65).unwrap();
        write_word_wrap(&path, Some(false)).unwrap();
        write_sidebar_width(&path, 420).unwrap();
        write_split_gap(&path, 48).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's notes"), "{text}");
        assert!(text.contains("opacity = 0.65"), "{text}");
        assert!(
            text.contains("[shortcuts]") && text.contains("app.quit"),
            "{text}"
        );
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.scale, 0.8);
        assert_eq!(loaded.config.ui_text_size, 1.3);
        assert_eq!(loaded.config.editor_zoom, 1.2);
        assert!(loaded.config.vim_mode);
        assert_eq!(loaded.config.color_scheme, "Adwaita");
        assert_eq!(loaded.config.reading_colors, READING_GRAY);
        assert_eq!(loaded.config.word_wrap, Some(false));
        assert_eq!(loaded.config.sidebar_width, 420);
        assert_eq!(loaded.config.split_gap, 48);
        assert_eq!(loaded.config.opacity, 0.65);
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
        write_word_wrap(&path, None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim(), "scale = 0.6\nword_wrap = \"auto\"", "{text}");
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.scale, 0.6);
        assert_eq!(loaded.config.opacity, DEFAULT_OPACITY);
        assert_eq!(loaded.config.word_wrap, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn spelling_is_on_for_prose_and_off_for_code_by_default() {
        let config = Config::default();
        assert!(config.spelling_enabled_for(None));
        assert!(config.spelling_enabled_for(Some("text")));
        assert!(config.spelling_enabled_for(Some("markdown")));
        assert!(!config.spelling_enabled_for(Some("rust")));
        assert!(!config.spelling_enabled_for(Some("nix")));
        assert_eq!(config.spelling_language_for(Some("markdown")), None);
    }

    #[test]
    fn spelling_entries_override_one_file_type() {
        let loaded = parse(
            r#"
            spelling_language = "en_GB"
            [spelling_files]
            markdown = "off"
            rust = "en_US"
            "#,
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let config = loaded.config;
        assert!(!config.spelling_enabled_for(Some("markdown")));
        assert!(config.spelling_enabled_for(Some("rust")));
        assert_eq!(
            config.spelling_language_for(Some("rust")).as_deref(),
            Some("en_US")
        );
        assert_eq!(
            config.spelling_language_for(Some("text")).as_deref(),
            Some("en_GB")
        );
        // The master switch wins over every entry.
        let mut off = config.clone();
        off.spelling = false;
        assert!(!off.spelling_enabled_for(Some("text")));
        assert!(!off.spelling_enabled_for(Some("rust")));
    }

    #[test]
    fn an_untitled_buffer_uses_the_plain_text_spelling_entry() {
        let loaded = parse("[spelling_files]\ntext = \"off\"\nmarkdown = \"en_GB\"\n");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(!loaded.config.spelling_enabled_for(None));
        assert!(!loaded.config.spelling_enabled_for(Some("text")));
        assert!(loaded.config.spelling_enabled_for(Some("markdown")));
        assert_eq!(loaded.config.spelling_language_for(None).as_deref(), None);
        assert_eq!(
            loaded
                .config
                .spelling_language_for(Some("markdown"))
                .as_deref(),
            Some("en_GB")
        );
    }

    #[test]
    fn a_bad_spelling_entry_is_dropped_with_a_warning() {
        let loaded = parse("[spelling_files]\nrust = 7\nmarkdown = \"\"\n");
        assert_eq!(loaded.warnings.len(), 2, "{:?}", loaded.warnings);
        assert!(loaded.config.spelling_files.is_empty());
    }

    #[test]
    fn writing_a_spelling_entry_keeps_the_other_tables() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-spelling-{}-{}",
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
        write_spelling_file(&path, "markdown", "en_US").unwrap();
        write_spelling_file(&path, "rust", SPELLING_OFF).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's notes"), "{text}");
        assert!(text.contains("[shortcuts]"), "{text}");
        let loaded = load(Some(&path));
        assert_eq!(
            loaded
                .config
                .spelling_files
                .get("markdown")
                .map(String::as_str),
            Some("en_US")
        );
        assert_eq!(
            loaded.config.spelling_files.get("rust").map(String::as_str),
            Some(SPELLING_OFF)
        );
        assert_eq!(loaded.config.opacity, 0.7);
        assert!(!dir.join("config.toml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_a_top_level_key_does_not_join_the_shortcuts_table() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-top-level-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[shortcuts]\napp.quit = \"<Control>q\"\n").unwrap();
        write_bool(&path, "vim_mode", true).unwrap();
        write_word_wrap(&path, Some(false)).unwrap();
        let loaded = load(Some(&path));
        assert!(loaded.config.vim_mode);
        assert_eq!(loaded.config.word_wrap, Some(false));
        assert_eq!(
            loaded.config.accelerator("app.quit").as_deref(),
            Some("<Control>q")
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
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

    #[test]
    fn the_lsp_table_reads_commands_enabled_and_inline_settings() {
        let loaded = parse(
            r#"
[lsp.rust]
command = ["/tmp/my-rust-analyzer", "--stdio"]
enabled = false
settings = { check = { command = "clippy" }, count = 3, on = true }
"#,
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let entry = loaded.config.lsp.get("rust").expect("the Rust entry");
        assert_eq!(
            entry.command.as_deref(),
            Some(["/tmp/my-rust-analyzer".to_string(), "--stdio".to_string()].as_slice())
        );
        assert_eq!(entry.enabled, Some(false));
        assert_eq!(
            entry.settings,
            Some(serde_json::json!({
                "check": { "command": "clippy" },
                "count": 3,
                "on": true,
            }))
        );
    }

    #[test]
    fn a_bad_lsp_entry_warns_without_losing_the_others() {
        let loaded = parse(
            r#"
[lsp.rust]
command = "not-an-array"
[lsp.nix]
enabled = true
settings = { nixpkgs = { expr = "import <nixpkgs> {}" } }
"#,
        );
        assert!(!loaded.config.lsp.contains_key("rust"));
        let nix = loaded.config.lsp.get("nix").expect("the Nix entry");
        assert_eq!(nix.enabled, Some(true));
        assert!(nix.settings.is_some());
        assert!(
            loaded
                .warnings
                .iter()
                .any(|warning| warning.contains("lsp.rust.command")),
            "{:?}",
            loaded.warnings
        );
    }

    #[test]
    fn writing_enabled_keeps_the_files_comments_and_the_other_keys() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-text-config-lsp-write-{}-{}",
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
            "# Keep me\n[lsp.rust]\n# the server I chose\ncommand = [\"rust-analyzer\", \"--stdio\"]\nsettings = { a = 1 }\n",
        )
        .unwrap();
        write_lsp_enabled(&path, "rust", false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Keep me"));
        assert!(text.contains("# the server I chose"));
        assert!(text.contains("enabled = false"));
        assert!(text.contains("command = [\"rust-analyzer\", \"--stdio\"]"));
        assert!(text.contains("settings = { a = 1 }"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
