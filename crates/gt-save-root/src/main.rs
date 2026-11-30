// SPDX-License-Identifier: GPL-3.0-or-later
//! The root save helper, `gimbal-text-save-root`.
//!
//! M1d builds it: `read <path>` and `write <path>`, with the refusals and the
//! owner/mode/xattr-preserving atomic replace. Until then it refuses every
//! call rather than doing anything half-built, and nothing in the app runs it.
#![forbid(unsafe_code)]

fn main() {
    eprintln!("[gimbal-text-save-root] not implemented until M1d");
    std::process::exit(2);
}
