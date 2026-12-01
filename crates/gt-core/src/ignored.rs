// SPDX-License-Identifier: GPL-3.0-or-later
//! `.gitignore` matching for the project tree.
//!
//! The matching itself is ripgrep's `ignore` crate. This wrapper keeps the
//! crate out of the UI, caches one matcher per directory, and applies git's
//! precedence: the global exclude file first, then `.git/info/exclude`, then
//! each `.gitignore` from the root down, with the nearest one winning.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ignore::gitignore::{self, Gitignore, GitignoreBuilder};

pub struct Ignorer {
    root: PathBuf,
    global: Gitignore,
    exclude: Option<Rc<Gitignore>>,
    /// One matcher per directory, or `None` when it has no `.gitignore`.
    matchers: RefCell<HashMap<PathBuf, Option<Rc<Gitignore>>>>,
}

impl Ignorer {
    /// Build the matcher for `root` with this machine's global git excludes.
    pub fn for_project(root: &Path) -> Self {
        let global = match gitignore::gitconfig_excludes_path() {
            Some(path) => build_matcher(&path, root).unwrap_or_else(Gitignore::empty),
            None => Gitignore::empty(),
        };
        Self::with_global(root, global)
    }

    /// Build with an explicit global matcher. Tests use this so the developer's
    /// own `~/.config/git/ignore` cannot change the result.
    fn with_global(root: &Path, global: Gitignore) -> Self {
        let exclude = build_matcher(&root.join(".git/info/exclude"), root).map(Rc::new);
        Self {
            root: root.to_path_buf(),
            global,
            exclude,
            matchers: RefCell::new(HashMap::new()),
        }
    }

    /// A matcher with a chosen global file, for crate tests that must not read
    /// the developer's own `~/.config/git/ignore`.
    #[cfg(test)]
    pub(crate) fn with_global_for_test(root: &Path, global: Gitignore) -> Self {
        Self::with_global(root, global)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether git would ignore `path`. `.git` itself (and anything below it)
    /// is always ignored; dotfiles such as `.editorconfig` are not.
    pub fn is_ignored(&self, path: &Path, is_dir: bool) -> bool {
        if !path.starts_with(&self.root) || path == self.root {
            return false;
        }
        if path
            .strip_prefix(&self.root)
            .ok()
            .is_some_and(|relative| relative.components().any(|part| part.as_os_str() == ".git"))
        {
            return true;
        }

        let mut verdict = verdict_of(&self.global, path, is_dir);
        if let Some(exclude) = &self.exclude {
            verdict = verdict_of(exclude, path, is_dir).or(verdict);
        }
        for directory in ancestors_to_root(&self.root, path) {
            if let Some(matcher) = self.matcher(&directory) {
                verdict = verdict_of(&matcher, path, is_dir).or(verdict);
            }
        }
        verdict.unwrap_or(false)
    }

    /// Forget one directory's matcher after its `.gitignore` changed.
    pub fn invalidate(&self, directory: &Path) {
        self.matchers.borrow_mut().remove(directory);
    }

    fn matcher(&self, directory: &Path) -> Option<Rc<Gitignore>> {
        if let Some(cached) = self.matchers.borrow().get(directory) {
            return cached.clone();
        }
        let matcher = build_matcher(&directory.join(".gitignore"), directory).map(Rc::new);
        self.matchers
            .borrow_mut()
            .insert(directory.to_path_buf(), matcher.clone());
        matcher
    }
}

fn verdict_of(matcher: &Gitignore, path: &Path, is_dir: bool) -> Option<bool> {
    let matched = matcher.matched_path_or_any_parents(path, is_dir);
    if matched.is_ignore() {
        Some(true)
    } else if matched.is_whitelist() {
        Some(false)
    } else {
        None
    }
}

fn build_matcher(file: &Path, root: &Path) -> Option<Gitignore> {
    if !file.is_file() {
        return None;
    }
    let mut builder = GitignoreBuilder::new(root);
    // A malformed line is dropped by the crate; the rest still applies.
    let _ = builder.add(file);
    builder.build().ok()
}

/// The directories whose `.gitignore` files apply to `path`, from the project
/// root down to the path's parent.
fn ancestors_to_root(root: &Path, path: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let mut current = path.parent();
    while let Some(directory) = current {
        if !directory.starts_with(root) {
            break;
        }
        directories.push(directory.to_path_buf());
        if directory == root {
            break;
        }
        current = directory.parent();
    }
    directories.reverse();
    directories
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gimbal-text-ignore-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn nested_gitignores_negations_and_directory_patterns_match_git() {
        let root = scratch("layout");
        fs::write(root.join(".gitignore"), "*.log\n!keep.log\nbuild/\n").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/.gitignore"), "*.tmp\n").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/out.txt"), "x").unwrap();
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::write(root.join(".git/info/exclude"), "secret.txt\n").unwrap();
        fs::write(root.join(".editorconfig"), "root = true\n").unwrap();

        let ignored = Ignorer::with_global(&root, Gitignore::empty());

        assert!(ignored.is_ignored(&root.join("a.log"), false));
        assert!(!ignored.is_ignored(&root.join("keep.log"), false));
        assert!(ignored.is_ignored(&root.join("build"), true));
        assert!(ignored.is_ignored(&root.join("build/out.txt"), false));
        assert!(ignored.is_ignored(&root.join("sub/b.tmp"), false));
        assert!(ignored.is_ignored(&root.join("secret.txt"), false));
        assert!(!ignored.is_ignored(&root.join(".editorconfig"), false));
        assert!(ignored.is_ignored(&root.join(".git"), true));
        assert!(ignored.is_ignored(&root.join(".git/config"), false));
        assert!(!ignored.is_ignored(&root.join("sub/keep.log"), false));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_global_exclude_is_the_lowest_priority() {
        let root = scratch("global");
        let global_file = root.join("global-ignore");
        fs::write(&global_file, "*.bin\n!local.bin\n").unwrap();
        let global = build_matcher(&global_file, &root).expect("a global matcher");
        let ignored = Ignorer::with_global(&root, global);
        assert!(ignored.is_ignored(&root.join("a.bin"), false));
        assert!(!ignored.is_ignored(&root.join("local.bin"), false));

        fs::write(root.join(".gitignore"), "!keep.bin\n").unwrap();
        ignored.invalidate(&root);
        assert!(!ignored.is_ignored(&root.join("keep.bin"), false));
        assert!(ignored.is_ignored(&root.join("other.bin"), false));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn changing_a_gitignore_is_seen_after_invalidate() {
        let root = scratch("invalidate");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".gitignore"), "*.tmp\n").unwrap();
        let ignored = Ignorer::with_global(&root, Gitignore::empty());
        assert!(!ignored.is_ignored(&sub.join("a.txt"), false));
        assert!(ignored.is_ignored(&sub.join("a.tmp"), false));

        fs::write(sub.join(".gitignore"), "*.txt\n").unwrap();
        ignored.invalidate(&sub);
        assert!(ignored.is_ignored(&sub.join("a.txt"), false));
        assert!(!ignored.is_ignored(&sub.join("a.tmp"), false));

        fs::remove_dir_all(&root).unwrap();
    }
}
