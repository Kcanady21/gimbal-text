// SPDX-License-Identifier: GPL-3.0-or-later
//! Gimbal Text's core: commands, config and path rules. No GTK.
//!
//! Everything a menu, a shortcut or (later) the command line can ask for is
//! a named command here; the UI only builds invocations and dispatches them.
#![forbid(unsafe_code)]

pub const APP_ID: &str = "io.github.kcanady21.GimbalText";
pub const APP_NAME: &str = "Gimbal Text";
pub const BINARY: &str = "gimbal-text";
pub const SAVE_ROOT_BINARY: &str = "gimbal-text-save-root";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod cli;
pub mod command;
pub mod config;
pub mod cursors;
pub mod desktop_keys;
pub mod document;
pub mod editorconfig;
pub mod format;
pub mod ignored;
pub mod lsp;
pub mod markdown;
pub mod markdown_pango;
pub mod navigation;
pub mod outline;
pub mod paths;
pub mod project;
pub mod quick_open;
pub mod recovery;
pub mod search;
pub mod session;
pub mod walk;
pub mod workspace;
