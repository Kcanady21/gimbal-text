// SPDX-License-Identifier: GPL-3.0-or-later
//! Walking a project folder on a thread of its own.
//!
//! One walker feeds both quick open and find in files. It uses the `ignore`
//! crate's `WalkBuilder`, the same engine as the tree's `Ignorer`: dotfiles are
//! included, `.git` is always skipped, nested `.gitignore` files,
//! `.git/info/exclude` and the global excludes apply, and `show_ignored`
//! includes what git would hide.
//!
//! The walker never follows symlinks (a full walk could loop), sends relative
//! paths in batches, and stops at [`MAX_FILES`] or when the caller sets the
//! cancel flag.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::WalkBuilder;

/// How many files one project list may hold. A walk past this reports that the
/// list was cut short instead of growing without bound.
pub const MAX_FILES: usize = 200_000;

/// How many paths one batch carries. Small enough for the main loop to keep
/// up, large enough that a 100,000-file project is a few hundred messages.
pub const BATCH: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WalkOptions {
    /// Include files that `.gitignore` hides, the way the tree's Show Ignored
    /// Files does.
    pub show_ignored: bool,
}

/// What the walker sends back. Paths are relative to the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalkEvent {
    Batch(Vec<PathBuf>),
    Done(WalkReport),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WalkReport {
    pub files: usize,
    /// The walk stopped at [`MAX_FILES`].
    pub truncated: bool,
    /// The walk stopped because the caller cancelled it.
    pub cancelled: bool,
}

/// A walk running on its own thread. Dropping it cancels the walk.
pub struct Walk {
    receiver: async_channel::Receiver<WalkEvent>,
    cancel: Arc<AtomicBool>,
}

impl Walk {
    /// Start walking `root`. The paths in each batch are relative to it.
    pub fn spawn(root: &Path, options: WalkOptions) -> Self {
        let (sender, receiver) = async_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        let root = root.to_path_buf();
        let name = format!(
            "gt-walk-{}",
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            let report = walk_with(&root, options, &thread_cancel, |paths| {
                sender.send_blocking(WalkEvent::Batch(paths)).is_ok()
            });
            let _ = sender.send_blocking(WalkEvent::Done(report));
        });
        if spawned.is_err() {
            // A thread that cannot start sends no `Done`; the UI sees a list
            // that never fills and logs it as an empty walk.
        }
        Self { receiver, cancel }
    }

    pub fn receiver(&self) -> &async_channel::Receiver<WalkEvent> {
        &self.receiver
    }

    /// Ask the walker to stop after the entry it is on. Safe to call twice.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Walk {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The walker configuration both quick open and find in files use. The tree's
/// `Ignorer` has the same rules: dotfiles in, `.git` out, nested `.gitignore`
/// files, `.git/info/exclude` and the global excludes applied.
pub(crate) fn builder(root: &Path, show_ignored: bool) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        // The tree only applies `.gitignore` files from the project root down;
        // a parent folder's rules must not leak in.
        .parents(false)
        .require_git(false)
        // The tree reads `.gitignore`, not ripgrep's own `.ignore` files.
        .ignore(false)
        .git_ignore(!show_ignored)
        .git_global(!show_ignored)
        .git_exclude(!show_ignored)
        // `.git` is always skipped, even with Show Ignored Files: it is not
        // project content and it can be enormous.
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

/// The walking loop, split out so the unit test can run it without a channel.
fn walk_with(
    root: &Path,
    options: WalkOptions,
    cancel: &AtomicBool,
    sink: impl FnMut(Vec<PathBuf>) -> bool,
) -> WalkReport {
    walk_with_limit(root, options, cancel, MAX_FILES, sink)
}

fn walk_with_limit(
    root: &Path,
    options: WalkOptions,
    cancel: &AtomicBool,
    limit: usize,
    mut sink: impl FnMut(Vec<PathBuf>) -> bool,
) -> WalkReport {
    let mut report = WalkReport::default();
    let mut batch = Vec::with_capacity(BATCH);
    for entry in builder(root, options.show_ignored).build() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
        if is_dir || entry.file_type().is_some_and(|kind| kind.is_symlink()) {
            continue;
        }
        if report.files >= limit {
            report.truncated = true;
            break;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        report.files += 1;
        batch.push(relative.to_path_buf());
        if batch.len() >= BATCH {
            let full = std::mem::replace(&mut batch, Vec::with_capacity(BATCH));
            if !sink(full) {
                report.cancelled = true;
                break;
            }
        }
    }
    if !batch.is_empty() && !report.cancelled && !sink(batch) {
        report.cancelled = true;
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ignored::Ignorer;
    use ignore::gitignore::Gitignore;
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gimbal-text-walk-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// The M2a scratch layout: a nested `.gitignore`, a negation, a directory
    /// pattern, `.git/info/exclude` and an ordinary dotfile.
    fn layout() -> PathBuf {
        let root = scratch("layout");
        fs::write(root.join(".gitignore"), "*.log\n!keep.log\nbuild/\n").unwrap();
        fs::write(root.join("a.log"), "ignored").unwrap();
        fs::write(root.join("keep.log"), "kept").unwrap();
        fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join(".editorconfig"), "root = true\n").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/out.txt"), "ignored too").unwrap();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join("src/a.rs"), "one\n").unwrap();
        fs::write(root.join("src/deep/b.rs"), "two\n").unwrap();
        fs::write(root.join("src/.gitignore"), "*.tmp\n").unwrap();
        fs::write(root.join("src/c.tmp"), "ignored by the nested file").unwrap();
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::write(root.join(".git/info/exclude"), "secret.txt\n").unwrap();
        fs::write(root.join(".git/config"), "[core]\n").unwrap();
        fs::write(root.join("secret.txt"), "excluded").unwrap();
        root
    }

    fn walked(root: &Path, options: WalkOptions) -> (Vec<PathBuf>, WalkReport) {
        let mut paths = Vec::new();
        let report = walk_with(root, options, &AtomicBool::new(false), |batch| {
            paths.extend(batch);
            true
        });
        (paths, report)
    }

    #[test]
    fn the_walker_and_the_ignorer_agree_on_the_m2a_layout() {
        let root = layout();
        let (paths, report) = walked(&root, WalkOptions::default());
        let seen: Vec<String> = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert!(seen.contains(&"main.rs".to_string()), "{seen:?}");
        assert!(seen.contains(&"keep.log".to_string()), "{seen:?}");
        assert!(seen.contains(&".editorconfig".to_string()), "{seen:?}");
        assert!(seen.contains(&"src/a.rs".to_string()), "{seen:?}");
        assert!(seen.contains(&"src/deep/b.rs".to_string()), "{seen:?}");
        for hidden in ["a.log", "build/out.txt", "src/c.tmp", "secret.txt"] {
            assert!(
                !seen.iter().any(|path| path == hidden),
                "{hidden} leaked: {seen:?}"
            );
        }
        assert!(
            !seen
                .iter()
                .any(|path| path == ".git" || path.starts_with(".git/")),
            "{seen:?}"
        );

        // Every path the walker yields is one the tree's matcher would show,
        // and every ordinary file it should show is there.
        let ignorer = Ignorer::with_global_for_test(&root, Gitignore::empty());
        for relative in &paths {
            assert!(
                !ignorer.is_ignored(&root.join(relative), false),
                "{} is ignored by the tree but walked",
                relative.display()
            );
        }
        assert_eq!(report.files, paths.len());
        assert!(!report.truncated);
        assert!(!report.cancelled);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ripgreps_own_ignore_files_are_not_read() {
        let root = layout();
        fs::write(root.join(".ignore"), "main.rs\n").unwrap();
        let (paths, _) = walked(&root, WalkOptions::default());
        assert!(
            paths.iter().any(|path| path == Path::new("main.rs")),
            "the tree does not read .ignore files, so the walker must not: {paths:?}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn show_ignored_includes_what_git_hides_but_never_dot_git() {
        let root = layout();
        let (paths, _) = walked(&root, WalkOptions { show_ignored: true });
        let seen: Vec<String> = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        for shown in [
            "a.log",
            "build/out.txt",
            "src/c.tmp",
            "secret.txt",
            ".gitignore",
            "src/.gitignore",
        ] {
            assert!(seen.iter().any(|path| path == shown), "{shown}: {seen:?}");
        }
        assert!(
            !seen
                .iter()
                .any(|path| path == ".git" || path.starts_with(".git/")),
            "{seen:?}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_cap_reports_that_the_list_was_cut_short() {
        let root = scratch("cap");
        for index in 0..6 {
            fs::write(root.join(format!("f{index}.txt")), "x").unwrap();
        }
        let mut paths = Vec::new();
        let report = walk_with_limit(
            &root,
            WalkOptions::default(),
            &AtomicBool::new(false),
            3,
            |batch| {
                paths.extend(batch);
                true
            },
        );
        assert_eq!(report.files, 3);
        assert!(report.truncated);
        assert_eq!(paths.len(), 3);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_cancelled_walk_stops_and_says_so() {
        let root = layout();
        let cancel = AtomicBool::new(true);
        let mut paths = Vec::new();
        let report = walk_with(&root, WalkOptions::default(), &cancel, |batch| {
            paths.extend(batch);
            true
        });
        assert!(report.cancelled);
        assert!(paths.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_sink_that_refuses_a_batch_stops_the_walk() {
        let root = scratch("batch");
        for index in 0..BATCH + 4 {
            fs::write(root.join(format!("f{index:04}.txt")), "x").unwrap();
        }
        let mut batches = 0;
        let report = walk_with(
            &root,
            WalkOptions::default(),
            &AtomicBool::new(false),
            |_| {
                batches += 1;
                false
            },
        );
        assert_eq!(batches, 1);
        assert!(report.cancelled);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn symlinks_are_not_followed() {
        let root = layout();
        let outside = scratch("outside");
        fs::write(outside.join("looped.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let (paths, _) = walked(&root, WalkOptions::default());
        assert!(
            !paths.iter().any(|path| path.starts_with("link")),
            "{paths:?}"
        );
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }
}
