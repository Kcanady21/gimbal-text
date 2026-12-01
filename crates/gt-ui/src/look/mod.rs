// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/mod.rs
//! One shared look: tokens, generated stylesheet, live theme, opacity and
//! motion. The process owns one `Look`; each window owns its own blur.
//! No other module builds CSS.

pub mod blur;
pub mod css;
pub mod icons;
pub mod motion;
pub mod scheme;
pub mod theme;
pub mod tokens;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use css::css_with_mono;
use gt_core::config::FOLLOW_DESKTOP;

type SchemeCallback = Box<dyn Fn()>;

pub struct Look {
    provider: gtk::CssProvider,
    /// The watcher owns its monitors; dropping this value stops them.
    _theme: theme::Watcher,
    scale: Cell<f64>,
    ui_text_size: Cell<f64>,
    opacity: Cell<f64>,
    font: Option<String>,
    /// The config's editor font, if it overrides the desktop's monospace.
    editor_font: Option<String>,
    editor_zoom: Cell<f64>,
    mono: RefCell<Option<String>>,
    /// The desktop's monospace setting. Dropping the settings object and its
    /// handler removes the watcher.
    mono_settings: RefCell<Option<gio::Settings>>,
    mono_handler: RefCell<Option<glib::SignalHandlerId>>,
    schemes: sourceview5::StyleSchemeManager,
    scheme: RefCell<Option<sourceview5::StyleScheme>>,
    color_scheme: RefCell<String>,
    scheme_callback: RefCell<Option<SchemeCallback>>,
}

impl Look {
    /// Install the one stylesheet provider for the display, start the theme
    /// monitor and build the first syntax scheme. Call once per process,
    /// before the first window.
    pub fn new(
        scale: f64,
        ui_text_size: f64,
        opacity: f64,
        font: Option<String>,
        editor_font: Option<String>,
        editor_zoom: f64,
        color_scheme: String,
    ) -> Rc<Self> {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        } else {
            crate::log!(
                "look",
                "no default display; the stylesheet is not installed"
            );
        }

        // The theme watcher regenerates the syntax scheme after its debounce.
        // It holds only a weak reference back to the look it belongs to.
        let slot: Rc<RefCell<Weak<Self>>> = Rc::new(RefCell::new(Weak::new()));
        let theme = {
            let slot = slot.clone();
            theme::Watcher::new(move || {
                if let Some(look) = slot.borrow().upgrade() {
                    look.reload_scheme();
                }
            })
        };

        let schemes = sourceview5::StyleSchemeManager::default();
        if let Some(dir) = style_dir() {
            schemes.append_search_path(&dir.to_string_lossy());
        }

        let look = Rc::new(Self {
            provider,
            _theme: theme,
            scale: Cell::new(scale),
            ui_text_size: Cell::new(ui_text_size),
            opacity: Cell::new(opacity),
            font,
            editor_font,
            editor_zoom: Cell::new(editor_zoom),
            mono: RefCell::new(None),
            mono_settings: RefCell::new(None),
            mono_handler: RefCell::new(None),
            schemes,
            scheme: RefCell::new(None),
            color_scheme: RefCell::new(color_scheme),
            scheme_callback: RefCell::new(None),
        });
        *slot.borrow_mut() = Rc::downgrade(&look);
        look.watch_monospace();
        look.watch_dark();
        look.reload();
        look.reload_scheme();
        look.log_sizes();
        look
    }

    /// Regenerate the stylesheet on the same provider.
    pub fn reload(&self) {
        let mono = self.effective_mono();
        let css = css_with_mono(
            self.scale.get(),
            self.font.as_deref(),
            mono.as_deref(),
            self.opacity.get(),
            self.editor_zoom.get(),
            self.ui_text_size.get(),
        );
        self.provider.load_from_string(&css);
    }

    pub fn set_scale(&self, scale: f64) {
        self.scale.set(scale);
        self.reload();
        self.log_sizes();
    }

    pub fn ui_text_size(&self) -> f64 {
        self.ui_text_size.get()
    }

    pub fn set_ui_text_size(&self, size: f64) {
        if (size - self.ui_text_size.get()).abs() < f64::EPSILON {
            return;
        }
        self.ui_text_size.set(size);
        self.reload();
        self.log_sizes();
    }

    /// The sizes a live check can read back from the log: one row's item text
    /// and its grown height at the current scale and text multiplier.
    pub fn log_sizes(&self) {
        use tokens::{DIR_ROW_H, TEXT_ITEM, row_height, scaled, ui_text_px};
        let scale = self.scale.get();
        let text = self.ui_text_size.get();
        let item = ui_text_px(TEXT_ITEM, scale, text);
        let row = row_height(scaled(DIR_ROW_H, scale), item);
        crate::log!(
            "look",
            "scale {scale:.2}, ui text {text:.2} → item {item} px, row {row} px"
        );
    }

    pub fn opacity(&self) -> f64 {
        self.opacity.get()
    }

    pub fn editor_zoom(&self) -> f64 {
        self.editor_zoom.get()
    }

    pub fn set_editor_zoom(&self, zoom: f64) {
        if (zoom - self.editor_zoom.get()).abs() < f64::EPSILON {
            return;
        }
        self.editor_zoom.set(zoom);
        self.reload();
    }

    /// The current syntax scheme, shared by every buffer.
    pub fn style_scheme(&self) -> Option<sourceview5::StyleScheme> {
        self.scheme.borrow().clone()
    }

    pub fn color_scheme(&self) -> String {
        self.color_scheme.borrow().clone()
    }

    /// Switch between "follow" and an installed GtkSourceView scheme id.
    pub fn set_color_scheme(&self, id: &str) {
        self.color_scheme.replace(id.to_string());
        self.reload_scheme();
    }

    /// Call `callback` after the palette changes (a theme rewrite, a dark
    /// switch, or a scheme choice). The callback must not set a scheme.
    pub fn set_on_scheme_change(&self, callback: impl Fn() + 'static) {
        *self.scheme_callback.borrow_mut() = Some(Box::new(callback));
    }

    /// The installed schemes as `(id, display name)`, sorted by name. The
    /// generated `gimbal` scheme is filtered out: "Follow desktop" is its
    /// menu entry.
    pub fn scheme_ids(&self) -> Vec<(String, String)> {
        let mut schemes: Vec<(String, String)> = self
            .schemes
            .scheme_ids()
            .into_iter()
            .filter(|id| id.as_str() != scheme::SCHEME_ID)
            .map(|id| {
                let name = self
                    .schemes
                    .scheme(&id)
                    .map(|scheme| scheme.name().to_string())
                    .unwrap_or_else(|| id.to_string());
                (id.to_string(), name)
            })
            .collect();
        schemes.sort_by_key(|(_, name)| name.to_lowercase());
        schemes
    }

    /// Regenerate (or reselect) the scheme. On a missing theme file the
    /// built-in Adwaita scheme is used, following libadwaita's dark setting.
    fn reload_scheme(&self) {
        let dark = adw::StyleManager::default().is_dark();
        let chosen = self.color_scheme.borrow().clone();
        let mut scheme = None;

        if chosen == FOLLOW_DESKTOP {
            match scheme::read_theme(&theme::noctalia_path(), dark) {
                Some(theme) => {
                    if let Some(dir) = style_dir() {
                        let path = dir.join("gimbal.xml");
                        let xml = scheme::render(&theme, dark);
                        match scheme::write(&path, &xml) {
                            Ok(()) => {
                                self.schemes.force_rescan();
                                scheme = self.schemes.scheme(scheme::SCHEME_ID);
                                crate::log!(
                                    "scheme",
                                    "regenerated {} and applied {:?}",
                                    path.display(),
                                    scheme.as_ref().map(|scheme| scheme.id())
                                );
                            }
                            Err(error) => {
                                crate::log!("scheme", "cannot write {}: {error}", path.display())
                            }
                        }
                    }
                }
                None => crate::log!(
                    "scheme",
                    "{} not found; using the built-in Adwaita scheme",
                    theme::noctalia_path().display()
                ),
            }
        } else {
            scheme = self.schemes.scheme(&chosen);
            if scheme.is_none() {
                crate::log!("scheme", "no style scheme {chosen:?}; falling back");
            }
        }

        if scheme.is_none() {
            let fallback = if dark { "Adwaita-dark" } else { "Adwaita" };
            scheme = self.schemes.scheme(fallback);
            crate::log!("scheme", "using {fallback}");
        }

        *self.scheme.borrow_mut() = scheme;
        if let Some(callback) = self.scheme_callback.borrow().as_ref() {
            callback();
        }
    }

    /// Follow the desktop's `monospace-font-name` setting. The generic family
    /// is only the fallback when the schema is absent.
    fn watch_monospace(self: &Rc<Self>) {
        let Some(source) = gio::SettingsSchemaSource::default() else {
            return;
        };
        if source.lookup("org.gnome.desktop.interface", true).is_none() {
            crate::log!(
                "look",
                "no org.gnome.desktop.interface schema; monospace uses the generic family"
            );
            return;
        }
        let settings = gio::Settings::new("org.gnome.desktop.interface");
        *self.mono.borrow_mut() = monospace_family(&settings);
        let weak: Weak<Self> = Rc::downgrade(self);
        let handler = settings.connect_changed(Some("monospace-font-name"), move |settings, _| {
            let Some(look) = weak.upgrade() else {
                return;
            };
            *look.mono.borrow_mut() = monospace_family(settings);
            look.reload();
        });
        *self.mono_handler.borrow_mut() = Some(handler);
        *self.mono_settings.borrow_mut() = Some(settings);
    }

    /// libadwaita's dark setting decides the fallback scheme, and a switch
    /// must replace a generated scheme that no longer matches.
    fn watch_dark(self: &Rc<Self>) {
        let manager = adw::StyleManager::default();
        let weak = Rc::downgrade(self);
        manager.connect_dark_notify(move |_| {
            if let Some(look) = weak.upgrade() {
                look.reload_scheme();
            }
        });
    }

    fn effective_mono(&self) -> Option<String> {
        self.editor_font
            .clone()
            .or_else(|| self.mono.borrow().clone())
    }
}

/// `$XDG_DATA_HOME/gimbal-text/styles`, or under `$HOME/.local/share`.
pub fn style_dir() -> Option<PathBuf> {
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(data_home).join("gimbal-text/styles"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".local/share/gimbal-text/styles"))
}

fn monospace_family(settings: &gio::Settings) -> Option<String> {
    let name = settings.string("monospace-font-name");
    let description = gtk::pango::FontDescription::from_string(name.as_str());
    description.family().map(|family| family.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_font_description_yields_its_family() {
        let description = gtk::pango::FontDescription::from_string("Iosevka 11");
        assert_eq!(description.family().as_deref(), Some("Iosevka"));
        let description = gtk::pango::FontDescription::from_string("Monospace 12");
        assert_eq!(description.family().as_deref(), Some("Monospace"));
    }

    #[test]
    fn the_style_folder_follows_xdg_data_home() {
        let dir = super::style_dir().expect("a style folder");
        assert!(dir.ends_with("gimbal-text/styles"), "{dir:?}");
    }
}
