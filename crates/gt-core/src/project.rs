// SPDX-License-Identifier: GPL-3.0-or-later
//! The window's project folder and the tree's ordering rules.
//!
//! A project is an existing directory, stored absolute and canonical. A window
//! may have none (plain tabs); [`ProjectSlot`] holds the open/replace/close
//! transition so the UI does not have to reimplement it.

use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// One project folder. Always absolute and canonical.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectError {
    Missing(PathBuf),
    NotADirectory(PathBuf),
    Io(PathBuf, String),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectError::Missing(path) => {
                write!(f, "{} does not exist", path.display())
            }
            ProjectError::NotADirectory(path) => {
                write!(f, "{} is not a folder", path.display())
            }
            ProjectError::Io(path, error) => {
                write!(f, "{}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for ProjectError {}

impl Project {
    /// Open `path` as a project. The stored root is canonical, so two spellings
    /// of the same folder compare equal.
    pub fn open(path: &Path) -> Result<Self, ProjectError> {
        let metadata = fs::metadata(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ProjectError::Missing(path.to_path_buf()),
            _ => ProjectError::Io(path.to_path_buf(), error.to_string()),
        })?;
        if !metadata.is_dir() {
            return Err(ProjectError::NotADirectory(path.to_path_buf()));
        }
        let root = fs::canonicalize(path)
            .map_err(|error| ProjectError::Io(path.to_path_buf(), error.to_string()))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The name shown in the sidebar title: the folder's own name, or the whole
    /// path for a root such as `/`.
    pub fn name(&self) -> String {
        crate::document::title_for_path(&self.root)
    }

    /// Whether `path` is inside this project. The caller passes a path from the
    /// tree or a canonical tab path; no filesystem lookup is done here.
    pub fn contains(&self, path: &Path) -> bool {
        path.is_absolute() && path.starts_with(&self.root)
    }

    /// `path` relative to the project root, when it is inside.
    pub fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        path.strip_prefix(&self.root).ok()
    }
}

/// A window's project slot: `None` until a folder is opened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSlot {
    project: Option<Project>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    /// There was no project before.
    First,
    /// A different project replaced the old one.
    Replaced(Project),
    /// The same folder was opened again; nothing changed.
    Same,
}

impl ProjectSlot {
    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    pub fn root(&self) -> Option<&Path> {
        self.project.as_ref().map(Project::root)
    }

    /// Put `project` in the slot. Returns what happened, including the project
    /// that was replaced, so the caller can log it or ask about modified tabs.
    pub fn open(&mut self, project: Project) -> Opened {
        match self.project.take() {
            None => {
                self.project = Some(project);
                Opened::First
            }
            Some(old) if old == project => {
                self.project = Some(project);
                Opened::Same
            }
            Some(old) => {
                self.project = Some(project);
                Opened::Replaced(old)
            }
        }
    }

    /// Close the project, returning the one that was open.
    pub fn close(&mut self) -> Option<Project> {
        self.project.take()
    }
}

/// The new path for `path` when `old` is renamed or moved to `new`.
///
/// A path equal to `old`, or below it, maps into `new`; a path outside `old`
/// does not match. The check is by path component, so `src2/a.txt` is not
/// below `src`.
pub fn moved_path(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(old).ok()?;
    if rest.as_os_str().is_empty() {
        Some(new.to_path_buf())
    } else {
        Some(new.join(rest))
    }
}

/// Natural, case-insensitive name order: `file2` before `file10`, `a` before
/// `B`. A tie on the folded name falls back to the bytes so the order is
/// stable for names that differ only in case.
pub fn compare_names(left: &str, right: &str) -> Ordering {
    let mut left_chars = left.chars().peekable();
    let mut right_chars = right.chars().peekable();
    loop {
        match (left_chars.peek().copied(), right_chars.peek().copied()) {
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                if a.is_ascii_digit() && b.is_ascii_digit() {
                    let left_number = take_number(&mut left_chars);
                    let right_number = take_number(&mut right_chars);
                    let ordering = compare_numbers(&left_number, &right_number);
                    if ordering != Ordering::Equal {
                        return ordering;
                    }
                } else {
                    left_chars.next();
                    right_chars.next();
                    let ordering = a.to_lowercase().next().cmp(&b.to_lowercase().next());
                    if ordering != Ordering::Equal {
                        return ordering;
                    }
                }
            }
        }
    }
}

fn take_number(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut number = String::new();
    while let Some(character) = chars.peek().copied() {
        if !character.is_ascii_digit() {
            break;
        }
        number.push(character);
        chars.next();
    }
    number
}

fn compare_numbers(left: &str, right: &str) -> Ordering {
    let left = left.trim_start_matches('0');
    let right = right.trim_start_matches('0');
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

/// Tree order: folders first, then files, each natural and case-insensitive.
pub fn compare_entries(
    left_name: &str,
    left_dir: bool,
    right_name: &str,
    right_dir: bool,
) -> Ordering {
    right_dir
        .cmp(&left_dir)
        .then_with(|| compare_names(left_name, right_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gimbal-text-project-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_project_is_canonical_and_has_a_name() {
        let folder = scratch("open");
        let project = Project::open(&folder).expect("a project");
        assert_eq!(project.root(), fs::canonicalize(&folder).unwrap());
        assert!(project.name().starts_with("gimbal-text-project-open-"));
        assert!(project.contains(project.root()));
        assert!(project.contains(&project.root().join("a.txt")));
        assert!(!project.contains(Path::new("/elsewhere")));
        assert_eq!(
            project.relative(&project.root().join("src/main.rs")),
            Some(Path::new("src/main.rs"))
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_missing_path_and_a_file_are_refused() {
        let folder = scratch("refuse");
        let file = folder.join("a.txt");
        fs::write(&file, "x").unwrap();
        assert!(matches!(
            Project::open(&folder.join("missing")),
            Err(ProjectError::Missing(_))
        ));
        assert!(matches!(
            Project::open(&file),
            Err(ProjectError::NotADirectory(_))
        ));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_slot_opens_replaces_and_closes() {
        let first = scratch("first");
        let second = scratch("second");
        let one = Project::open(&first).unwrap();
        let two = Project::open(&second).unwrap();

        let mut slot = ProjectSlot::default();
        assert_eq!(slot.open(one.clone()), Opened::First);
        assert_eq!(slot.project(), Some(&one));
        assert_eq!(slot.open(one.clone()), Opened::Same);
        assert_eq!(slot.open(two.clone()), Opened::Replaced(one.clone()));
        assert_eq!(slot.project(), Some(&two));
        assert_eq!(slot.close(), Some(two));
        assert_eq!(slot.project(), None);
        assert_eq!(slot.close(), None);

        fs::remove_dir_all(&first).unwrap();
        fs::remove_dir_all(&second).unwrap();
    }

    #[test]
    fn a_move_carries_the_item_and_its_descendants() {
        let old = Path::new("/project/src");
        let new = Path::new("/project/lib");
        assert_eq!(
            moved_path(Path::new("/project/src"), old, new),
            Some(PathBuf::from("/project/lib"))
        );
        assert_eq!(
            moved_path(Path::new("/project/src/a/b.txt"), old, new),
            Some(PathBuf::from("/project/lib/a/b.txt"))
        );
        assert_eq!(moved_path(Path::new("/project/src2/a.txt"), old, new), None);
        assert_eq!(moved_path(Path::new("/project/src-old/a"), old, new), None);
        assert_eq!(moved_path(Path::new("/project/other.txt"), old, new), None);
        assert_eq!(moved_path(Path::new("/elsewhere/src/a"), old, new), None);
    }

    #[test]
    fn names_sort_naturally_and_case_insensitively() {
        assert_eq!(compare_names("file2", "file10"), Ordering::Less);
        assert_eq!(compare_names("File2", "file10"), Ordering::Less);
        assert_eq!(compare_names("a", "B"), Ordering::Less);
        assert_eq!(compare_names("same", "same"), Ordering::Equal);
        assert_eq!(compare_names("file02", "file2"), Ordering::Less);
        assert_eq!(compare_names("x", "x1"), Ordering::Less);
    }

    #[test]
    fn folders_come_before_files_then_natural_order() {
        let mut names = [
            ("file10", false),
            ("zeta", true),
            ("file2", false),
            ("Alpha", true),
        ];
        names.sort_by(|left, right| compare_entries(left.0, left.1, right.0, right.1));
        assert_eq!(
            names,
            [
                ("Alpha", true),
                ("zeta", true),
                ("file2", false),
                ("file10", false),
            ]
        );
    }
}
