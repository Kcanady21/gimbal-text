// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/log.rs
//! The always-on log file.
//!
//! `crate::log!` writes every line to `$XDG_STATE_HOME/gimbal-text/logs/gimbal.log`
//! and, when `GIMBAL_LOG=1`, to stderr too. `crate::log_verbose!` is the
//! high-volume half: it writes only when `GIMBAL_LOG=1`.
//!
//! The file is opened once, in append mode, and each line goes out with one
//! `write_all`, so a crash loses at most the line in progress. A failure to
//! open or write falls back to stderr; logging never stops the app.
//!
//! Trimmed from Gimbal Files' module: the run marker and crash records, the
//! fatal-signal handler and the `unsafe` libc declarations are not here yet.
//! P2ae's bug reports are M1's last part; this part keeps the everyday log.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicI8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::glib;

/// Rotate the log once it passes this size.
pub const LOG_LIMIT: u64 = 1_048_576;

static START: OnceLock<Instant> = OnceLock::new();
static SINK: Mutex<Option<FileSink>> = Mutex::new(None);
static BYTES: Mutex<u64> = Mutex::new(0);
static PANIC_HOOK: OnceLock<()> = OnceLock::new();
static GLIB_WRITER: OnceLock<()> = OnceLock::new();

#[cfg(test)]
static VERBOSE_OVERRIDE: AtomicI8 = AtomicI8::new(-1);

struct FileSink(File);

pub fn start() {
    START.get_or_init(Instant::now);
}

pub fn elapsed_secs() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn verbose_enabled() -> bool {
    #[cfg(test)]
    match VERBOSE_OVERRIDE.load(Ordering::Relaxed) {
        1 => return true,
        0 => return false,
        _ => {}
    }
    static VERBOSE: OnceLock<bool> = OnceLock::new();
    *VERBOSE.get_or_init(|| std::env::var("GIMBAL_LOG").as_deref() == Ok("1"))
}

#[cfg(test)]
fn set_verbose_for_test(value: Option<bool>) {
    let state = match value {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    };
    VERBOSE_OVERRIDE.store(state, Ordering::Relaxed);
}

fn sink() -> std::sync::MutexGuard<'static, Option<FileSink>> {
    SINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn bytes() -> std::sync::MutexGuard<'static, u64> {
    BYTES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wall_clock() -> String {
    let Ok(now) = glib::DateTime::now_local() else {
        return "0000-00-00T00:00:00.000".to_string();
    };
    let Ok(text) = now.format("%Y-%m-%dT%H:%M:%S.%f") else {
        return "0000-00-00T00:00:00.000".to_string();
    };
    let text = text.to_string();
    // `%f` is microseconds; a log line keeps milliseconds.
    text.get(..23).map(str::to_string).unwrap_or(text)
}

fn make_line(module: &str, message: std::fmt::Arguments<'_>) -> String {
    format!(
        "{} [gimbal {:.3}] {}: {}\n",
        wall_clock(),
        elapsed_secs(),
        module,
        message
    )
}

/// Write one line. Everyday lines always reach the file and reach stderr only
/// with `GIMBAL_LOG=1`; verbose lines need the variable for both.
pub fn write_line(module: &str, message: std::fmt::Arguments<'_>, verbose: bool) {
    if verbose && !verbose_enabled() {
        return;
    }
    let line = make_line(module, message);
    let wrote_file = write_to_file(&line);
    if !wrote_file || verbose_enabled() {
        eprint!("{line}");
    }
}

fn write_to_file(line: &str) -> bool {
    let mut guard = sink();
    let Some(file) = guard.as_mut() else {
        return false;
    };
    let mut size = bytes();
    if size.saturating_add(line.len() as u64) > LOG_LIMIT {
        *guard = None;
        let Some(path) = log_path() else {
            return false;
        };
        let _ = rotate(&path);
        if let Ok(file) = open_log(&path) {
            *size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            *guard = Some(FileSink(file));
        }
        let Some(file) = guard.as_mut() else {
            return false;
        };
        return file.0.write_all(line.as_bytes()).is_ok();
    }
    match file.0.write_all(line.as_bytes()) {
        Ok(()) => {
            *size += line.len() as u64;
            true
        }
        Err(_) => false,
    }
}

/// `$XDG_STATE_HOME/gimbal-text/logs/gimbal.log`, or under
/// `$HOME/.local/state`.
pub fn log_path() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(state_home).join("gimbal-text/logs/gimbal.log"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".local/state/gimbal-text/logs/gimbal.log"))
}

fn open_log(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Move the log to `.1`, replacing the previous one.
pub fn rotate(path: &Path) -> std::io::Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    let old = PathBuf::from(old);
    let _ = fs::remove_file(&old);
    fs::rename(path, &old)
}

/// Open this run's log and write the header line.
pub fn init_primary() {
    start();
    let Some(path) = log_path() else {
        crate::log!("log", "no XDG_STATE_HOME or HOME; logging to stderr only");
        return;
    };
    let _ = rotate(&path);
    match open_log(&path) {
        Ok(file) => {
            *bytes() = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            *sink() = Some(FileSink(file));
        }
        Err(error) => {
            crate::log!("log", "cannot open {}: {error}", path.display());
            return;
        }
    }
    crate::log!(
        "run",
        "Gimbal Text {}; GTK {}; libadwaita {}; XDG_CURRENT_DESKTOP={}; display={}; started {}",
        env!("CARGO_PKG_VERSION"),
        format!(
            "{}.{}.{}",
            gtk::major_version(),
            gtk::minor_version(),
            gtk::micro_version()
        ),
        format!(
            "{}.{}.{}",
            adw::major_version(),
            adw::minor_version(),
            adw::micro_version()
        ),
        std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unset".to_string()),
        display_kind(),
        wall_clock()
    );
}

fn display_kind() -> String {
    use glib::prelude::ObjectExt;
    let Some(display) = gtk::gdk::Display::default() else {
        return if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            "Wayland".to_string()
        } else if std::env::var_os("DISPLAY").is_some() {
            "X11".to_string()
        } else {
            "unknown".to_string()
        };
    };
    let name = display.type_().name();
    if name.contains("Wayland") {
        "Wayland".to_string()
    } else if name.contains("X11") {
        "X11".to_string()
    } else {
        name.to_string()
    }
}

pub fn shutdown() {
    *sink() = None;
}

pub fn install_panic_hook() {
    if PANIC_HOOK.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|message| (*message).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_string());
        let location = info
            .location()
            .map(|location| {
                format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )
            })
            .unwrap_or_else(|| "unknown location".to_string());
        write_line("panic", format_args!("{message} at {location}"), false);
        write_line(
            "panic",
            format_args!(
                "forced backtrace:\n{}",
                std::backtrace::Backtrace::force_capture()
            ),
            false,
        );
        previous(info);
    }));
}

/// GLib's structured log writer. Warnings and criticals always reach the
/// file; `Message`, `Info` and `Debug` only with `GIMBAL_LOG=1`. The default
/// writer still prints to stderr.
pub fn install_glib_writer() {
    if GLIB_WRITER.set(()).is_err() {
        return;
    }
    glib::log_set_writer_func(|level, fields| {
        let field = |name: &str| {
            fields
                .iter()
                .find(|field| field.key() == name)
                .and_then(|field| field.value_str())
                .unwrap_or("")
        };
        let always = matches!(
            level,
            glib::LogLevel::Error | glib::LogLevel::Critical | glib::LogLevel::Warning
        );
        if always || verbose_enabled() {
            let domain = field("GLIB_DOMAIN");
            let message = field("MESSAGE");
            let label = match level {
                glib::LogLevel::Error => "error",
                glib::LogLevel::Critical => "critical",
                glib::LogLevel::Warning => "warning",
                glib::LogLevel::Message => "message",
                glib::LogLevel::Info => "info",
                glib::LogLevel::Debug => "debug",
            };
            let domain = if domain.is_empty() { "GLib" } else { domain };
            let line = make_line("glib", format_args!("{domain} {label}: {message}"));
            let _ = write_to_file(&line);
        }
        glib::log_writer_default(level, fields)
    });
}

#[cfg(test)]
fn install_test_sink(file: File) {
    *bytes() = 0;
    *sink() = Some(FileSink(file));
}

#[cfg(test)]
fn clear_test_sink() {
    *sink() = None;
}

#[macro_export]
macro_rules! log {
    ($module:literal, $($arg:tt)*) => {{
        $crate::log::write_line($module, format_args!($($arg)*), false);
    }};
}

#[macro_export]
macro_rules! log_verbose {
    ($module:literal, $($arg:tt)*) => {{
        $crate::log::write_line($module, format_args!($($arg)*), true);
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "gimbal-text-log-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn the_line_format_has_the_wall_clock_and_run_time_prefixes() {
        let line = make_line("module", format_args!("message"));
        assert!(line.contains(" [gimbal "), "{line}");
        assert!(line.contains("] module: message\n"), "{line}");
        let wall = &line[..line.find(" [gimbal ").expect("prefix")];
        assert_eq!(wall.len(), 23, "{line}");
        assert_eq!(&wall[4..5], "-", "{line}");
        assert_eq!(&wall[10..11], "T", "{line}");
        assert_eq!(&wall[19..20], ".", "{line}");
    }

    #[test]
    fn everyday_lines_reach_the_file_and_verbose_lines_need_the_variable() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = scratch("verbose");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        install_test_sink(file);
        set_verbose_for_test(None);

        write_line("test", format_args!("everyday line"), false);
        write_line("test", format_args!("verbose line"), true);
        clear_test_sink();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("everyday line"), "{text}");
        assert!(!text.contains("verbose line"), "{text}");

        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        install_test_sink(file);
        set_verbose_for_test(Some(true));
        write_line("test", format_args!("verbose line"), true);
        set_verbose_for_test(None);
        clear_test_sink();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("verbose line"), "{text}");
        // `scratch` names a file directly in the temp dir, so its parent is
        // `/tmp` itself: remove only the file. (Until Dec 1 this removed the
        // parent directory, deleting the user's newest /tmp entries.)
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn rotation_keeps_one_previous_log() {
        let dir = scratch("rotate");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gimbal.log");
        std::fs::write(&path, "old\n").unwrap();
        rotate(&path).unwrap();
        let old = dir.join("gimbal.log.1");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old\n");
        assert!(!path.exists());
        // A second rotation replaces, not keeps, the previous file.
        std::fs::write(&path, "new\n").unwrap();
        rotate(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "new\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_log_path_is_under_xdg_state_home() {
        let path = log_path().expect("a log path");
        assert!(path.ends_with("gimbal-text/logs/gimbal.log"), "{path:?}");
    }
}
