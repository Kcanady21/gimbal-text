# Fixes from the Dec 22 review

Kyle, Dec 22: "Build the fixes here", after a review of the Gimbal OS code. Built by Claude on
0.1.2.

## What was wrong

- **Edits typed while a save waited were marked saved.** An administrator save waits for the
  password, and the tab stays editable. When it ended, the tab was marked saved as it was *then*,
  its recovery copy was removed, and a close could go on. An ordinary save had the same hole for a
  shorter time.
- **Save never looked at the file on disk.** Only the file monitor noticed another program's
  change, and it's muted during a save and silent on some network and FUSE folders.
- **Reopen with Encoding** read the line endings from the raw bytes, so a UTF-16 file with Windows
  line endings came back as old Mac ones (CR), and the next save wrote them that way.

## What it does now

- A save remembers what it set out to write (`SaveMark`). If the tab changed meanwhile it stays
  unsaved, keeps its recovery copy, isn't closed, and says: "Saved “X”, but not what you changed
  during the save. Save again to keep that too."
- Before writing, Save compares the file with the version the tab last had. If another program
  changed it, nothing is written: the Reload / Keep Mine banner shows, with "Not saved: another
  program changed “X”. Choose Reload or Keep Mine." After Keep Mine a save goes ahead. The same
  bytes with a new time (`touch`) aren't a change, for files up to 8 MiB.
- **Found by the live check:** a tab brought back from its recovery copy didn't know which version
  of the file it belonged to, so its save still replaced a newer file. The recovery copy now keeps
  the file's time and size (`disk_modified_ns`, `disk_size` in its `.toml`), so a change made
  between the crash and the restart is noticed too. A copy written by 0.1.2 has neither; then only
  changes after the restart are.
- A file another program creates under a new tab's name is a change too.
- The line endings are read from the decoded text.

## Checked

- **[observed]** fmt, clippy, `cargo deny`, the release build, and every test on a private
  headless Mango: 669 passed, 6 ignored. Four new UI tests. The three written before the live
  check fail on the old behaviour; the recovery one wasn't run against it (the live check showed
  the fault).
- **[observed]** Live, the release build with its own bus, home and settings (no key or pointer
  sent): a recovery copy for `notes.txt`, which another program had changed since. Save wrote
  nothing and showed the banner; Keep Mine and Save wrote the tab's text. Script and picture:
  `gimbal-manager-prompts/review-dec22-logs/`.

## Limits

- A change made on disk while the administrator password is being asked for is still replaced: the
  check runs before the question, and the helper doesn't repeat it.
- The administrator save itself wasn't run live: it needs a real password.

## Released

**Released Dec 22, 2026 as 0.1.3** (Kyle: "Release them"), together with the other apps' review
fixes: Gimbal Manager 0.75.0 (`0eaea01`), Gimbal Files 0.5.1 (`5ad1c1d`), Gimbal Text 0.1.3
(`5032db3`). gimbal-nix main = stable = `1daf176`, cache `381e7ab` (15 paths, verified). On the
release commit: 669 tests passed, none failed; fmt, clippy, the release build and `cargo deny`
passed. Kyle's whole system was built before `stable` moved.
