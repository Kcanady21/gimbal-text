// SPDX-License-Identifier: GPL-3.0-or-later
//! Spell checking through libspelling.
//!
//! One `SpellingTextBufferAdapter` per tab, created only while the file type
//! has spell check on. The adapter adds libspelling's own squiggle tag and
//! exposes the correction menu model the editor shows on right-click.

use gtk::prelude::*;
use libspelling::{Checker, Provider, TextBufferAdapter};

/// Create an enabled adapter for `buffer` in `language` (the provider's
/// default when `None`).
pub fn adapter(buffer: &sourceview5::Buffer, language: Option<&str>) -> TextBufferAdapter {
    let provider = Provider::default();
    let checker = Checker::new(Some(&provider), language);
    let adapter = TextBufferAdapter::new(buffer, &checker);
    adapter.set_enabled(true);
    adapter
}

/// The installed dictionaries as `(code, display name)`, sorted by name.
/// An empty list means libspelling found no provider (for example when no
/// hunspell/enchant dictionary is installed).
pub fn languages() -> Vec<(String, String)> {
    let provider = Provider::default();
    let model = provider.list_languages();
    let mut languages = Vec::new();
    for index in 0..model.n_items() {
        let Some(language) = model
            .item(index)
            .and_then(|item| item.downcast::<libspelling::Language>().ok())
        else {
            continue;
        };
        let (Some(code), Some(name)) = (language.code(), language.name()) else {
            continue;
        };
        languages.push((code.to_string(), name.to_string()));
    }
    languages.sort_by_key(|(_, name)| name.to_lowercase());
    languages
}

/// The provider's default language code, for the menu's "Default" row.
pub fn default_language() -> Option<String> {
    Provider::default()
        .default_code()
        .map(|code| code.to_string())
}
