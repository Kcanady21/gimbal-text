// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from gimbal-files 7a56702: crates/fm-core/src/session.rs
//! Named sessions: every window's project, sidebar, groups and views as TOML.
//!
//! The working session lives at
//! `$XDG_STATE_HOME/gimbal-text/sessions/<name>.toml`, and
//! `$XDG_STATE_HOME/gimbal-text/session-current` holds the name in use. A
//! relative or missing `XDG_STATE_HOME` falls back to `~/.local/state`.
//!
//! Ids are never written. A group's columns name its tabs by position, and a
//! window's focused tab is a flat position across its groups. A path that is
//! not UTF-8 is written as an inline table `{ bytes = [ … ] }`; both forms are
//! read. Every save writes the whole document through a temporary file and a
//! rename.
//!
//! Missing files are the UI's business: [`load`] removes a tab whose file no
//! longer exists, repairs its group's columns, and reports how many were
//! skipped. An empty workspace is never saved, so closing the last window
//! leaves the previous layout for the next start.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use toml_edit::{Array, ArrayOfTables, Document, DocumentMut, InlineTable, Item, Table, Value};

use crate::workspace::{Heights, Width};

pub const SESSION_VERSION: i64 = 1;
pub const DEFAULT_NAME: &str = "Default";
pub const SESSION_DIR: &str = "gimbal-text/sessions";
pub const CURRENT_FILE: &str = "gimbal-text/session-current";
/// The config's default sidebar width, in design pixels.
pub const DEFAULT_SIDEBAR_WIDTH: u32 = 348;

/// One named session: every window, in any order, and the focused one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub focused_window: usize,
    pub windows: Vec<WindowState>,
}

impl Session {
    /// One empty window with one empty Untitled tab, for a missing or bad
    /// session file.
    pub fn fresh() -> Self {
        Self {
            focused_window: 0,
            windows: vec![WindowState::default()],
        }
    }

    /// The number of views (tiles) the session holds.
    pub fn view_count(&self) -> usize {
        self.windows
            .iter()
            .flat_map(|window| &window.groups)
            .map(|group| group.tabs.len())
            .sum()
    }
}

/// One window's project, sidebar, strip and groups.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowState {
    pub project: Option<PathBuf>,
    pub sidebar_visible: bool,
    pub sidebar_width: u32,
    /// The focused view, flat across `groups` in strip order.
    pub focused_tab: usize,
    /// The window's groups in strip (pill) order.
    pub groups: Vec<GroupState>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            project: None,
            sidebar_visible: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            focused_tab: 0,
            groups: vec![GroupState::default()],
        }
    }
}

/// One group: a normal pill with one tab or a split with several.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupState {
    pub name: Option<String>,
    pub number: u32,
    /// The columns, each listing positions in `tabs`, top to bottom.
    pub columns: Vec<Vec<usize>>,
    pub heights: Vec<Heights>,
    pub widths: Vec<Width>,
    /// The tabs in column order.
    pub tabs: Vec<TabState>,
}

impl Default for GroupState {
    fn default() -> Self {
        Self {
            name: None,
            number: 1,
            columns: vec![vec![0]],
            heights: vec![Heights::Default],
            widths: vec![Width::Default],
            tabs: vec![TabState::default()],
        }
    }
}

/// What a tile shows. Older session files have no `kind` and are editors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabKind {
    #[default]
    Editor,
    /// A Markdown preview of the file in `file`.
    Preview,
}

impl TabKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Preview => "preview",
        }
    }

    fn from_str(value: &str) -> Self {
        match value {
            "preview" => Self::Preview,
            _ => Self::Editor,
        }
    }
}

/// One view: its file (or an empty Untitled tab), cursor, selection and scroll.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabState {
    /// `Editor` for an ordinary view, `Preview` for the rendered tile.
    pub kind: TabKind,
    /// `None` is an Untitled tab. Its text is left to recovery; the tab is
    /// restored empty so the layout stays the same.
    pub file: Option<PathBuf>,
    /// Zero-based cursor line and column.
    pub cursor_line: i32,
    pub cursor_column: i32,
    /// Zero-based selection bounds, when the view had a selection.
    pub selection: Option<SelectionState>,
    /// The view's own scroller, in the same units GTK's adjustments use.
    pub scroll_x: f64,
    pub scroll_y: f64,
    /// A Markdown file shown rendered in place of its editor, with this
    /// one-based source line at the top. `None` shows the source.
    pub rendered_line: Option<u32>,
}

/// A view's selection, as two zero-based line/column points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionState {
    pub start_line: i32,
    pub start_column: i32,
    pub end_line: i32,
    pub end_column: i32,
}

/// What was wrong with a session file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionProblem {
    /// The file could not be read.
    Read { path: PathBuf, message: String },
    /// The file was not valid TOML.
    Parse { path: PathBuf, message: String },
    /// The file's `version` was missing or not 1.
    UnsupportedVersion { path: PathBuf, version: Option<i64> },
}

impl fmt::Display for SessionProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, message } => {
                write!(
                    f,
                    "{}: could not read the session: {message}",
                    path.display()
                )
            }
            Self::Parse { path, message } => write!(
                f,
                "{}: could not parse the session: {message}",
                path.display()
            ),
            Self::UnsupportedVersion { path, version } => match version {
                Some(version) => write!(
                    f,
                    "{}: session version {version} is not supported; expected {SESSION_VERSION}",
                    path.display()
                ),
                None => write!(
                    f,
                    "{}: the session has no version; expected {SESSION_VERSION}",
                    path.display()
                ),
            },
        }
    }
}

impl std::error::Error for SessionProblem {}

/// The two files a set of named sessions uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub sessions: PathBuf,
    pub current: PathBuf,
}

/// `$XDG_STATE_HOME/gimbal-text/…`, or under `~/.local/state`. A relative
/// XDG directory falls back to home.
pub fn paths(xdg_state_home: Option<&Path>, home: Option<&Path>) -> Option<Paths> {
    let root = match xdg_state_home {
        Some(directory) if directory.is_absolute() => directory.to_path_buf(),
        _ => home?.join(".local").join("state"),
    };
    Some(Paths {
        sessions: root.join(SESSION_DIR),
        current: root.join(CURRENT_FILE),
    })
}

/// [`paths`] from the process environment.
pub fn default_paths() -> Option<Paths> {
    let xdg = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    paths(xdg.as_deref(), home.as_deref())
}

/// A session name may not be empty, a path separator, or `.`/`..`.
pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

/// The file one session name uses. The caller validates the name first.
pub fn session_file(paths: &Paths, name: &str) -> PathBuf {
    paths.sessions.join(format!("{}.toml", name.trim()))
}

/// The current session's name, or [`DEFAULT_NAME`] when the file is missing,
/// empty or malformed.
pub fn read_current(paths: &Paths) -> String {
    fs::read_to_string(&paths.current)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|name| valid_name(name))
        .unwrap_or_else(|| DEFAULT_NAME.to_string())
}

/// Write the name of the session in use.
pub fn write_current(paths: &Paths, name: &str) -> io::Result<()> {
    let name = name.trim();
    if !valid_name(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the session name is not valid",
        ));
    }
    if let Some(parent) = paths.current.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomic(&paths.current, name.as_bytes())
}

/// One entry in the session picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub name: String,
    pub files: usize,
    pub modified: Option<SystemTime>,
}

/// Every session file in `paths.sessions`, newest first. A bad file is still
/// listed; its file count is whatever could be read.
pub fn list(paths: &Paths, home: &Path) -> Vec<SessionInfo> {
    let Ok(entries) = fs::read_dir(&paths.sessions) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !valid_name(name) {
            continue;
        }
        let files = load_with(&path, home, |_| true)
            .session
            .windows
            .iter()
            .flat_map(|window| &window.groups)
            .flat_map(|group| &group.tabs)
            .filter(|tab| tab.file.is_some())
            .count();
        let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
        sessions.push(SessionInfo {
            name: name.to_string(),
            files,
            modified,
        });
    }
    sessions.sort_by(|left, right| {
        right
            .modified
            .cmp(&left.modified)
            .then_with(|| left.name.cmp(&right.name))
    });
    sessions
}

/// A short "2 hours ago" label for the picker.
pub fn ago(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(modified) = modified else {
        return "never".to_string();
    };
    let seconds = now
        .duration_since(modified)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    match seconds {
        0..=59 => "just now".to_string(),
        60..=3599 => {
            let minutes = seconds / 60;
            format!("{minutes} minute{} ago", plural(minutes))
        }
        3600..=86_399 => {
            let hours = seconds / 3600;
            format!("{hours} hour{} ago", plural(hours))
        }
        86_400..=172_799 => "yesterday".to_string(),
        172_800..=2_591_999 => {
            let days = seconds / 86_400;
            format!("{days} days ago")
        }
        _ => {
            let days = seconds / 86_400;
            format!("{} days ago", days)
        }
    }
}

fn plural(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// The result of reading one session file.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub session: Session,
    pub problems: Vec<SessionProblem>,
    /// Files that no longer exist and were therefore skipped.
    pub missing_files: usize,
}

/// Save the session, unless it has no windows. An empty workspace leaves the
/// previous file alone.
pub fn save(path: &Path, session: &Session) -> io::Result<()> {
    if session.windows.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomic(path, document_for(session).to_string().as_bytes())
}

/// Load one session. A missing file gives [`Session::fresh`] without a
/// problem; an unreadable, unparsable or wrong-version file gives a fresh
/// session and one problem. A file that no longer exists is skipped.
pub fn load(path: impl AsRef<Path>, home: &Path, exists: impl Fn(&Path) -> bool) -> Loaded {
    load_with(path.as_ref(), home, exists)
}

fn load_with(path: &Path, home: &Path, exists: impl Fn(&Path) -> bool) -> Loaded {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Loaded {
                session: Session::fresh(),
                problems: Vec::new(),
                missing_files: 0,
            };
        }
        Err(error) => {
            return Loaded {
                session: Session::fresh(),
                problems: vec![SessionProblem::Read {
                    path: path.to_path_buf(),
                    message: error.to_string(),
                }],
                missing_files: 0,
            };
        }
    };

    let document = match Document::parse(text.as_str()) {
        Ok(document) => document,
        Err(error) => {
            return Loaded {
                session: Session::fresh(),
                problems: vec![SessionProblem::Parse {
                    path: path.to_path_buf(),
                    message: error.message().to_string(),
                }],
                missing_files: 0,
            };
        }
    };

    let root = document.as_table();
    let version = root.get("version").and_then(Item::as_integer);
    if version != Some(SESSION_VERSION) {
        return Loaded {
            session: Session::fresh(),
            problems: vec![SessionProblem::UnsupportedVersion {
                path: path.to_path_buf(),
                version,
            }],
            missing_files: 0,
        };
    }

    let mut session = Session {
        focused_window: root
            .get("focused_window")
            .and_then(Item::as_integer)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0),
        windows: Vec::new(),
    };
    if let Some(windows) = root.get("window").and_then(Item::as_array_of_tables) {
        for window in windows.iter() {
            session.windows.push(read_window(window, home));
        }
    }
    if session.windows.is_empty() {
        session = Session::fresh();
    }

    let missing = prune_missing(&mut session, &exists);
    Loaded {
        session,
        problems: Vec::new(),
        missing_files: missing,
    }
}

/// Copy a bad session file to `<name>.toml.bad`, replacing an older copy, and
/// return the copy's path.
pub fn preserve_bad(path: &Path) -> io::Result<PathBuf> {
    let mut name = path
        .file_name()
        .unwrap_or_else(|| OsStr::new("session.toml"))
        .to_os_string();
    name.push(".bad");
    let bad = path.with_file_name(name);
    fs::copy(path, &bad)?;
    Ok(bad)
}

// -------------------------------------------------------------------------
// Reading
// -------------------------------------------------------------------------

fn read_window(table: &Table, home: &Path) -> WindowState {
    let groups = table
        .get("group")
        .and_then(Item::as_array_of_tables)
        .map(|groups| {
            groups
                .iter()
                .enumerate()
                .map(|(index, group)| read_group(group, home, index))
                .collect()
        })
        .unwrap_or_default();
    WindowState {
        project: table
            .get("project")
            .and_then(Item::as_value)
            .and_then(read_os)
            .map(PathBuf::from),
        sidebar_visible: table
            .get("sidebar_visible")
            .and_then(Item::as_bool)
            .unwrap_or(true),
        sidebar_width: table
            .get("sidebar_width")
            .and_then(Item::as_integer)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(DEFAULT_SIDEBAR_WIDTH),
        focused_tab: table
            .get("focused_tab")
            .and_then(Item::as_integer)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0),
        groups,
    }
}

fn read_group(table: &Table, home: &Path, index: usize) -> GroupState {
    GroupState {
        name: table.get("name").and_then(Item::as_str).map(str::to_string),
        number: table
            .get("number")
            .and_then(Item::as_integer)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(index as u32 + 1),
        columns: read_columns(table.get("columns")),
        heights: read_heights(table.get("heights")),
        widths: read_widths(table.get("widths")),
        tabs: table
            .get("tab")
            .and_then(Item::as_array_of_tables)
            .map(|tabs| tabs.iter().map(|tab| read_tab(tab, home)).collect())
            .unwrap_or_default(),
    }
}

fn read_tab(table: &Table, _home: &Path) -> TabState {
    TabState {
        kind: table
            .get("kind")
            .and_then(Item::as_str)
            .map(TabKind::from_str)
            .unwrap_or_default(),
        file: table
            .get("file")
            .and_then(Item::as_value)
            .and_then(read_os)
            .map(PathBuf::from),
        cursor_line: read_i32(table.get("cursor_line")),
        cursor_column: read_i32(table.get("cursor_column")),
        selection: read_selection(table),
        scroll_x: read_f64(table.get("scroll_x")),
        scroll_y: read_f64(table.get("scroll_y")),
        rendered_line: table
            .get("rendered_line")
            .and_then(Item::as_integer)
            .map(|line| line.clamp(1, i64::from(i32::MAX)) as u32),
    }
}

fn read_i32(item: Option<&Item>) -> i32 {
    item.and_then(Item::as_integer)
        .map(|value| value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
        .unwrap_or(0)
        .max(0)
}

fn read_f64(item: Option<&Item>) -> f64 {
    item.and_then(Item::as_float)
        .or_else(|| item.and_then(Item::as_integer).map(|value| value as f64))
        .unwrap_or(0.0)
}

fn read_selection(table: &Table) -> Option<SelectionState> {
    let number = |key: &str| table.get(key).and_then(Item::as_integer);
    Some(SelectionState {
        start_line: i32::try_from(number("selection_start_line")?).ok()?.max(0),
        start_column: i32::try_from(number("selection_start_column")?)
            .ok()?
            .max(0),
        end_line: i32::try_from(number("selection_end_line")?).ok()?.max(0),
        end_column: i32::try_from(number("selection_end_column")?).ok()?.max(0),
    })
}

fn read_columns(item: Option<&Item>) -> Vec<Vec<usize>> {
    let Some(array) = item.and_then(Item::as_array) else {
        return vec![vec![0]];
    };
    array
        .iter()
        .filter_map(|value| {
            value.as_array().map(|values| {
                values
                    .iter()
                    .map(|value| {
                        value
                            .as_integer()
                            .and_then(|value| usize::try_from(value).ok())
                            .unwrap_or(usize::MAX)
                    })
                    .collect()
            })
        })
        .collect()
}

fn read_heights(item: Option<&Item>) -> Vec<Heights> {
    let Some(array) = item.and_then(Item::as_array) else {
        return Vec::new();
    };
    array
        .iter()
        .map(|value| {
            value
                .as_array()
                .map(|values| {
                    Heights::Hand(
                        values
                            .iter()
                            .filter_map(Value::as_integer)
                            .map(|value| {
                                value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
                            })
                            .collect(),
                    )
                })
                .unwrap_or(Heights::Default)
        })
        .collect()
}

fn read_widths(item: Option<&Item>) -> Vec<Width> {
    let Some(array) = item.and_then(Item::as_array) else {
        return Vec::new();
    };
    array
        .iter()
        .map(|value| {
            value
                .as_integer()
                .map(|value| {
                    Width::Hand(value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
                })
                .unwrap_or(Width::Default)
        })
        .collect()
}

fn read_os(value: &Value) -> Option<OsString> {
    if let Some(text) = value.as_str() {
        return Some(OsString::from(text));
    }
    let table = value.as_inline_table()?;
    let array = table.get("bytes")?.as_array()?;
    let mut bytes = Vec::with_capacity(array.len());
    for byte in array.iter() {
        bytes.push(u8::try_from(byte.as_integer()?).ok()?);
    }
    Some(OsString::from_vec(bytes))
}

// -------------------------------------------------------------------------
// Pruning missing files
// -------------------------------------------------------------------------

/// Remove tabs whose file no longer exists, repairing each group's columns,
/// heights and widths. A split left with one tile becomes a normal tab.
fn prune_missing(session: &mut Session, exists: &impl Fn(&Path) -> bool) -> usize {
    let mut missing = 0;
    for window in &mut session.windows {
        let focused = window.focused_tab;
        let mut mapped_focus = None;
        let mut old_flat = 0;
        let mut new_flat = 0;
        let mut groups = Vec::new();
        for group in std::mem::take(&mut window.groups) {
            let old_len = group.tabs.len();
            let removed: Vec<bool> = group
                .tabs
                .iter()
                .map(|tab| {
                    let gone = tab.file.as_deref().is_some_and(|path| !exists(path));
                    if gone {
                        missing += 1;
                    }
                    gone
                })
                .collect();
            let kept = removed.iter().filter(|gone| !**gone).count();
            if kept > 0 {
                if focused >= old_flat && focused < old_flat + old_len {
                    let within = focused - old_flat;
                    mapped_focus =
                        Some(new_flat + removed[..within].iter().filter(|gone| !**gone).count());
                }
                groups.push(prune_group(group, &removed));
                new_flat += kept;
            }
            old_flat += old_len;
        }
        if groups.is_empty() {
            groups.push(GroupState::default());
        }
        window.groups = groups;
        let total: usize = window.groups.iter().map(|group| group.tabs.len()).sum();
        window.focused_tab = mapped_focus
            .filter(|index| *index < total)
            .unwrap_or_else(|| focused.min(total.saturating_sub(1)));
    }
    missing
}

/// Remove the marked positions from one group, keeping the layout consistent.
fn prune_group(group: GroupState, removed: &[bool]) -> GroupState {
    let old_columns = group.columns;
    let mut columns: Vec<Vec<usize>> = Vec::new();
    let mut heights: Vec<Heights> = Vec::new();
    let mut widths: Vec<Width> = Vec::new();
    for (index, column) in old_columns.iter().enumerate() {
        let kept: Vec<usize> = column
            .iter()
            .copied()
            .filter(|position| !removed.get(*position).copied().unwrap_or(true))
            .collect();
        if kept.is_empty() {
            continue;
        }
        columns.push(kept);
        heights.push(prune_height(
            group.heights.get(index).unwrap_or(&Heights::Default),
            Some(column),
            removed,
        ));
        widths.push(group.widths.get(index).copied().unwrap_or(Width::Default));
    }

    // Remap the surviving positions to their dense new positions.
    let mut remap = vec![None; removed.len()];
    let mut next = 0;
    for (index, gone) in removed.iter().enumerate() {
        if !gone {
            remap[index] = Some(next);
            next += 1;
        }
    }
    for column in &mut columns {
        for index in column.iter_mut() {
            *index = remap.get(*index).copied().flatten().unwrap_or(0);
        }
    }
    let tabs: Vec<TabState> = group
        .tabs
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !removed[*index])
        .map(|(_, tab)| tab)
        .collect();
    let total = tabs.len();

    if total >= 2 && columns.len() < 2 {
        let mut values = columns.pop().unwrap_or_default();
        let moved = values.pop().unwrap_or(0);
        let mut moved_height = heights.pop().unwrap_or(Heights::Default);
        if let Heights::Hand(values) = &mut moved_height {
            values.pop();
        }
        columns = vec![values, vec![moved]];
        heights = vec![moved_height, Heights::Default];
        widths = vec![Width::Default, Width::Default];
    }
    if total == 1 {
        columns = vec![vec![0]];
        heights = vec![Heights::Default];
        widths = vec![Width::Default];
    }

    GroupState {
        name: group.name,
        number: group.number,
        columns,
        heights,
        widths,
        tabs,
    }
}

fn prune_height(height: &Heights, old_column: Option<&Vec<usize>>, removed: &[bool]) -> Heights {
    let Heights::Hand(values) = height else {
        return Heights::Default;
    };
    let Some(old_column) = old_column else {
        return Heights::Default;
    };
    if values.len() != old_column.len() {
        return Heights::Default;
    }
    let kept: Vec<i32> = values
        .iter()
        .zip(old_column)
        .filter(|(_, index)| !removed.get(**index).copied().unwrap_or(true))
        .map(|(value, _)| *value)
        .collect();
    if kept.is_empty() {
        Heights::Default
    } else {
        Heights::Hand(kept)
    }
}

// -------------------------------------------------------------------------
// Writing
// -------------------------------------------------------------------------

fn document_for(session: &Session) -> DocumentMut {
    let mut document = DocumentMut::new();
    let root = document.as_table_mut();
    root.insert("version", Item::Value(Value::from(SESSION_VERSION)));
    root.insert(
        "focused_window",
        Item::Value(Value::from(session.focused_window as i64)),
    );
    let mut windows = ArrayOfTables::new();
    for window in &session.windows {
        windows.push(window_table(window));
    }
    root.insert("window", Item::ArrayOfTables(windows));
    document
}

fn window_table(window: &WindowState) -> Table {
    let mut table = Table::new();
    if let Some(project) = &window.project {
        table.insert("project", Item::Value(path_value(project)));
    }
    table.insert(
        "sidebar_visible",
        Item::Value(Value::from(window.sidebar_visible)),
    );
    table.insert(
        "sidebar_width",
        Item::Value(Value::from(i64::from(window.sidebar_width))),
    );
    table.insert(
        "focused_tab",
        Item::Value(Value::from(window.focused_tab as i64)),
    );
    let mut groups = ArrayOfTables::new();
    for group in &window.groups {
        groups.push(group_table(group));
    }
    table.insert("group", Item::ArrayOfTables(groups));
    table
}

fn group_table(group: &GroupState) -> Table {
    let mut table = Table::new();
    if let Some(name) = &group.name {
        table.insert("name", Item::Value(Value::from(name.clone())));
    }
    table.insert("number", Item::Value(Value::from(i64::from(group.number))));
    let mut heights = Array::new();
    for height in &group.heights {
        heights.push(heights_value(height));
    }
    table.insert("heights", Item::Value(Value::Array(heights)));
    let mut widths = Array::new();
    for width in &group.widths {
        widths.push(width_value(width));
    }
    table.insert("widths", Item::Value(Value::Array(widths)));
    let mut columns = Array::new();
    for column in &group.columns {
        let mut indices = Array::new();
        for index in column {
            indices.push(Value::from(*index as i64));
        }
        columns.push(Value::Array(indices));
    }
    table.insert("columns", Item::Value(Value::Array(columns)));
    let mut tabs = ArrayOfTables::new();
    for tab in &group.tabs {
        tabs.push(tab_table(tab));
    }
    table.insert("tab", Item::ArrayOfTables(tabs));
    table
}

fn tab_table(tab: &TabState) -> Table {
    let mut table = Table::new();
    if tab.kind != TabKind::Editor {
        table.insert("kind", Item::Value(Value::from(tab.kind.as_str())));
    }
    if let Some(file) = &tab.file {
        table.insert("file", Item::Value(path_value(file)));
    }
    table.insert(
        "cursor_line",
        Item::Value(Value::from(i64::from(tab.cursor_line))),
    );
    table.insert(
        "cursor_column",
        Item::Value(Value::from(i64::from(tab.cursor_column))),
    );
    if let Some(selection) = &tab.selection {
        table.insert(
            "selection_start_line",
            Item::Value(Value::from(i64::from(selection.start_line))),
        );
        table.insert(
            "selection_start_column",
            Item::Value(Value::from(i64::from(selection.start_column))),
        );
        table.insert(
            "selection_end_line",
            Item::Value(Value::from(i64::from(selection.end_line))),
        );
        table.insert(
            "selection_end_column",
            Item::Value(Value::from(i64::from(selection.end_column))),
        );
    }
    table.insert("scroll_x", Item::Value(Value::from(tab.scroll_x)));
    table.insert("scroll_y", Item::Value(Value::from(tab.scroll_y)));
    if let Some(line) = tab.rendered_line {
        table.insert("rendered_line", Item::Value(Value::from(i64::from(line))));
    }
    table
}

fn heights_value(heights: &Heights) -> Value {
    match heights {
        Heights::Default => Value::from("default"),
        Heights::Hand(values) => {
            let mut array = Array::new();
            for value in values {
                array.push(Value::from(i64::from(*value)));
            }
            Value::Array(array)
        }
    }
}

fn width_value(width: &Width) -> Value {
    match width {
        Width::Default => Value::from("default"),
        Width::Hand(value) => Value::from(i64::from(*value)),
    }
}

fn path_value(path: &Path) -> Value {
    os_value(path.as_os_str())
}

fn os_value(value: &OsStr) -> Value {
    match value.to_str() {
        Some(text) => Value::from(text.to_string()),
        None => {
            let mut table = InlineTable::new();
            let mut array = Array::new();
            for byte in value.as_bytes() {
                array.push(Value::from(i64::from(*byte)));
            }
            table.insert("bytes", Value::Array(array));
            Value::InlineTable(table)
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, UNIX_EPOCH};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "gimbal-text-m2d-{tag}-{}-{sequence}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn write(&self, name: &str, contents: &str) -> PathBuf {
            let path = self.path.join(name);
            fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn tab(file: Option<&str>, line: i32) -> TabState {
        TabState {
            kind: TabKind::Editor,
            file: file.map(PathBuf::from),
            cursor_line: line,
            cursor_column: 4,
            selection: (line > 0).then_some(SelectionState {
                start_line: line,
                start_column: 1,
                end_line: line,
                end_column: 3,
            }),
            scroll_x: 0.0,
            scroll_y: f64::from(line * 10),
            rendered_line: None,
        }
    }

    fn rich_session(home: &Path) -> Session {
        let window = WindowState {
            project: Some(home.join("work")),
            sidebar_visible: false,
            sidebar_width: 412,
            focused_tab: 2,
            groups: vec![
                GroupState {
                    name: Some("Build & test".to_string()),
                    number: 1,
                    columns: vec![vec![0, 1], vec![2], vec![3]],
                    heights: vec![
                        Heights::Hand(vec![420, 260]),
                        Heights::Hand(vec![310]),
                        Heights::Default,
                    ],
                    widths: vec![Width::Hand(700), Width::Hand(600), Width::Default],
                    tabs: vec![
                        tab(Some("/tmp/a.txt"), 12),
                        tab(Some("/tmp/b.txt"), 2),
                        tab(Some("/tmp/c.txt"), 7),
                        tab(None, 0),
                    ],
                },
                GroupState {
                    name: None,
                    number: 2,
                    columns: vec![vec![0]],
                    heights: vec![Heights::Default],
                    widths: vec![Width::Default],
                    tabs: vec![tab(Some("/tmp/d.txt"), 1)],
                },
            ],
        };
        Session {
            focused_window: 0,
            windows: vec![
                window,
                WindowState {
                    project: None,
                    sidebar_visible: true,
                    sidebar_width: DEFAULT_SIDEBAR_WIDTH,
                    focused_tab: 1,
                    groups: vec![GroupState {
                        name: None,
                        number: 1,
                        columns: vec![vec![0], vec![1]],
                        heights: vec![Heights::Default, Heights::Default],
                        widths: vec![Width::Default, Width::Default],
                        tabs: vec![tab(Some("/tmp/e.txt"), 3), tab(Some("/tmp/f.txt"), 9)],
                    }],
                },
            ],
        }
    }

    #[test]
    fn path_rules_follow_xdg_state_home() {
        let home = Path::new("/home/kyle");
        let state = paths(Some(Path::new("/tmp/state")), Some(home)).unwrap();
        assert_eq!(
            state.current,
            PathBuf::from("/tmp/state/gimbal-text/session-current")
        );
        assert_eq!(
            session_file(&state, "Thesis"),
            PathBuf::from("/tmp/state/gimbal-text/sessions/Thesis.toml")
        );
        assert_eq!(
            session_file(&state, " Thesis "),
            PathBuf::from("/tmp/state/gimbal-text/sessions/Thesis.toml")
        );
        let fallback = paths(Some(Path::new("relative")), Some(home)).unwrap();
        assert_eq!(
            fallback.current,
            PathBuf::from("/home/kyle/.local/state/gimbal-text/session-current")
        );
        assert!(paths(None, None).is_none());
    }

    #[test]
    fn names_reject_paths_and_dot_names() {
        assert!(valid_name("Default"));
        assert!(valid_name("My Thesis"));
        assert!(!valid_name(""));
        assert!(!valid_name("   "));
        assert!(!valid_name("."));
        assert!(!valid_name(".."));
        assert!(!valid_name("sub/Thesis"));
        assert!(!valid_name("a\0b"));
    }

    #[test]
    fn a_rich_session_round_trips() {
        let temp = TempDir::new("rich");
        let home = temp.path();
        let session = rich_session(home);
        let path = temp.path().join("Default.toml");

        save(&path, &session).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("version = 1"));
        assert!(text.contains("[[window]]"));
        assert!(text.contains("[[window.group]]"));
        assert!(text.contains("[[window.group.tab]]"));
        assert!(text.contains("name = \"Build & test\""));
        assert!(text.contains("700"));

        let loaded = load(&path, home, |_| true);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.missing_files, 0);
        assert_eq!(loaded.session, session);
        loaded.session.windows.iter().for_each(|window| {
            let total: usize = window.groups.iter().map(|group| group.tabs.len()).sum();
            assert!(window.focused_tab < total);
        });
    }

    #[test]
    fn a_preview_tile_keeps_its_kind_and_document() {
        let temp = TempDir::new("preview");
        let home = temp.path();
        let file = temp.write("notes.md", "# Notes\n");
        let mut session = Session::fresh();
        session.windows[0].groups[0].tabs = vec![
            tab(Some(file.to_str().unwrap()), 2),
            TabState {
                kind: TabKind::Preview,
                file: Some(file.clone()),
                cursor_line: 7,
                cursor_column: 0,
                selection: None,
                scroll_x: 0.0,
                scroll_y: 120.0,
                rendered_line: None,
            },
        ];
        session.windows[0].groups[0].columns = vec![vec![0], vec![1]];
        let path = temp.path().join("Default.toml");
        save(&path, &session).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("kind = \"preview\""), "{text}");

        let loaded = load(&path, home, |_| true);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        let tabs = &loaded.session.windows[0].groups[0].tabs;
        assert_eq!(tabs[0].kind, TabKind::Editor);
        assert_eq!(tabs[1].kind, TabKind::Preview);
        assert_eq!(tabs[1].file.as_deref(), Some(file.as_path()));
        assert_eq!(tabs[1].cursor_line, 7);
        assert_eq!(tabs[1].scroll_y, 120.0);
    }

    #[test]
    fn a_rendered_markdown_view_keeps_its_line() {
        let temp = TempDir::new("rendered");
        let home = temp.path();
        let file = temp.write("notes.md", "# Notes\n");
        let mut session = Session::fresh();
        let source = tab(Some(file.to_str().unwrap()), 2);
        let rendered = TabState {
            rendered_line: Some(41),
            ..source.clone()
        };
        session.windows[0].groups[0].tabs = vec![source, rendered];
        session.windows[0].groups[0].columns = vec![vec![0], vec![1]];
        let path = temp.path().join("Default.toml");
        save(&path, &session).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        // A source view writes nothing new, so its entry reads as before.
        assert_eq!(text.matches("rendered_line").count(), 1, "{text}");

        let loaded = load(&path, home, |_| true);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        let tabs = &loaded.session.windows[0].groups[0].tabs;
        assert_eq!(tabs[0].rendered_line, None);
        assert_eq!(tabs[1].rendered_line, Some(41));
        assert_eq!(tabs[1].kind, TabKind::Editor);
        assert_eq!(tabs[1].cursor_line, 2);

        fs::write(
            &path,
            text.replace("rendered_line = 41", "rendered_line = -3"),
        )
        .unwrap();
        let loaded = load(&path, home, |_| true);
        let tabs = &loaded.session.windows[0].groups[0].tabs;
        assert_eq!(tabs[1].rendered_line, Some(1), "a bad line is the first");
    }

    #[test]
    fn missing_files_are_skipped_and_the_columns_repair() {
        let temp = TempDir::new("missing");
        let home = temp.path();
        let mut session = rich_session(home);
        // The three-column split loses its middle tile and one whole column.
        session.windows[0].groups[0].tabs[1].file = Some(home.join("missing-b.txt"));
        session.windows[0].groups[0].tabs[2].file = Some(home.join("missing-c.txt"));
        session.windows[1].groups[0].tabs.truncate(1);
        session.windows[1].groups[0].columns = vec![vec![0]];
        session.windows[1].groups[0].heights = vec![Heights::Default];
        session.windows[1].groups[0].widths = vec![Width::Default];
        session.windows[1].focused_tab = 0;

        let path = temp.path().join("pruned.toml");
        save(&path, &session).unwrap();
        let loaded = load(&path, home, |candidate| {
            candidate == Path::new("/tmp/a.txt")
                || candidate == Path::new("/tmp/d.txt")
                || candidate == Path::new("/tmp/e.txt")
                || candidate == Path::new("/tmp/f.txt")
        });
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.missing_files, 2);
        let group = &loaded.session.windows[0].groups[0];
        assert_eq!(group.tabs.len(), 2);
        assert_eq!(group.columns, vec![vec![0], vec![1]]);
        assert_eq!(group.heights.len(), 2);
        assert_eq!(group.widths.len(), 2);
    }

    #[test]
    fn a_split_left_with_one_tile_becomes_a_normal_tab() {
        let temp = TempDir::new("one-tile");
        let home = temp.path();
        let mut session = Session::fresh();
        session.windows[0].groups[0] = GroupState {
            name: None,
            number: 1,
            columns: vec![vec![0], vec![1]],
            heights: vec![Heights::Default, Heights::Default],
            widths: vec![Width::Default, Width::Default],
            tabs: vec![tab(Some("/tmp/kept.txt"), 5), tab(Some("/tmp/gone.txt"), 0)],
        };
        let path = temp.path().join("one.toml");
        save(&path, &session).unwrap();
        let loaded = load(&path, home, |candidate| {
            candidate == Path::new("/tmp/kept.txt")
        });
        assert_eq!(loaded.missing_files, 1);
        let group = &loaded.session.windows[0].groups[0];
        assert_eq!(group.tabs.len(), 1);
        assert_eq!(group.columns, vec![vec![0]]);
        assert_eq!(group.heights, vec![Heights::Default]);
        assert_eq!(group.widths, vec![Width::Default]);
    }

    #[test]
    fn a_non_utf8_file_path_round_trips() {
        let temp = TempDir::new("non-utf8");
        let home = temp.path();
        let path = home.join(OsString::from_vec(b"gimbal-\xff.txt".to_vec()));
        let mut session = Session::fresh();
        session.windows[0].groups[0].tabs[0].file = Some(path.clone());
        session.windows[0].groups[0].tabs[0].cursor_line = 8;

        let file = temp.path().join("bytes.toml");
        save(&file, &session).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("bytes = ["));
        let loaded = load(&file, home, |_| true);
        assert_eq!(loaded.session.windows[0].groups[0].tabs[0].file, Some(path));
        assert_eq!(loaded.session.windows[0].groups[0].tabs[0].cursor_line, 8);
    }

    #[test]
    fn a_bad_file_gives_a_fresh_session_and_preserves_a_copy() {
        let temp = TempDir::new("bad");
        let home = temp.path();
        let path = temp.write("Default.toml", "[window\n");
        let loaded = load(&path, home, |_| true);
        assert!(matches!(
            loaded.problems.as_slice(),
            [SessionProblem::Parse { .. }]
        ));
        assert_eq!(loaded.session, Session::fresh());
        let bad = preserve_bad(&path).unwrap();
        assert_eq!(bad, path.with_file_name("Default.toml.bad"));
        assert_eq!(fs::read_to_string(&bad).unwrap(), "[window\n");
    }

    #[test]
    fn a_wrong_version_gives_a_fresh_session() {
        let temp = TempDir::new("version");
        let home = temp.path();
        let path = temp.write("Future.toml", "version = 2\n");
        let loaded = load(&path, home, |_| true);
        assert!(matches!(
            loaded.problems.as_slice(),
            [SessionProblem::UnsupportedVersion {
                version: Some(2),
                ..
            }]
        ));
        assert_eq!(loaded.session, Session::fresh());
    }

    #[test]
    fn an_empty_workspace_leaves_the_previous_file_alone() {
        let temp = TempDir::new("empty");
        let path = temp.write("Default.toml", "the previous session");
        save(&path, &Session::default()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "the previous session");
    }

    #[test]
    fn the_session_picker_lists_newest_first() {
        let temp = TempDir::new("list");
        let home = temp.path();
        let paths = Paths {
            sessions: temp.path().join("sessions"),
            current: temp.path().join("session-current"),
        };
        fs::create_dir_all(&paths.sessions).unwrap();
        for (name, file) in [("Default", Some("/tmp/a.txt")), ("Thesis", None)] {
            let mut session = Session::fresh();
            session.windows[0].groups[0].tabs[0].file = file.map(PathBuf::from);
            save(&session_file(&paths, name), &session).unwrap();
        }
        // Bad files are not listed as sessions.
        temp.write("sessions/Default.toml.bad", "bad");
        let listed = list(&paths, home);
        assert_eq!(listed.len(), 2);
        let names: Vec<&str> = listed.iter().map(|info| info.name.as_str()).collect();
        assert!(names.contains(&"Default"));
        assert!(names.contains(&"Thesis"));
        let default = listed.iter().find(|info| info.name == "Default").unwrap();
        assert_eq!(default.files, 1);
        let thesis = listed.iter().find(|info| info.name == "Thesis").unwrap();
        assert_eq!(thesis.files, 0);
    }

    #[test]
    fn the_current_name_is_validated() {
        let temp = TempDir::new("current");
        let paths = Paths {
            sessions: temp.path().join("sessions"),
            current: temp.path().join("session-current"),
        };
        assert_eq!(read_current(&paths), DEFAULT_NAME);
        write_current(&paths, "Thesis").unwrap();
        assert_eq!(read_current(&paths), "Thesis");
        fs::write(&paths.current, "../bad").unwrap();
        assert_eq!(read_current(&paths), DEFAULT_NAME);
    }

    #[test]
    fn relative_times_read_naturally() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert_eq!(ago(None, now), "never");
        assert_eq!(ago(Some(now - Duration::from_secs(10)), now), "just now");
        assert_eq!(
            ago(Some(now - Duration::from_secs(60)), now),
            "1 minute ago"
        );
        assert_eq!(
            ago(Some(now - Duration::from_secs(7200)), now),
            "2 hours ago"
        );
        assert_eq!(
            ago(Some(now - Duration::from_secs(90_000)), now),
            "yesterday"
        );
        assert_eq!(
            ago(Some(now - Duration::from_secs(3 * 86_400)), now),
            "3 days ago"
        );
    }
}
