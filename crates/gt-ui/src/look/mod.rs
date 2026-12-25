// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/mod.rs
//! One shared look: tokens, generated stylesheet, live theme, opacity and
//! motion. The process owns one `Look`; each window owns its own blur.
//! No other module builds CSS.

pub mod blur;
pub mod css;
pub mod icons;
pub mod motion;
pub mod preview;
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
    font: RefCell<Option<String>>,
    /// The config's editor font, if it overrides the desktop's monospace.
    editor_font: RefCell<Option<String>>,
    editor_zoom: Cell<f64>,
    mono: RefCell<Option<String>>,
    /// The desktop's monospace setting. Dropping the settings object and its
    /// handler removes the watcher.
    mono_settings: RefCell<Option<gio::Settings>>,
    mono_handler: RefCell<Option<glib::SignalHandlerId>>,
    schemes: sourceview5::StyleSchemeManager,
    scheme: RefCell<Option<sourceview5::StyleScheme>>,
    color_scheme: RefCell<String>,
    reading_colors: RefCell<String>,
    scheme_callback: RefCell<Option<SchemeCallback>>,
}

impl Look {
    /// Install the one stylesheet provider for the display, start the theme
    /// monitor and build the first syntax scheme. Call once per process,
    /// before the first window.
    pub fn new(config: &gt_core::config::Config) -> Rc<Self> {
        let scale = config.scale;
        let ui_text_size = config.ui_text_size;
        let opacity = config.opacity;
        let font = config.font.clone();
        let editor_font = config.editor_font.clone();
        let editor_zoom = config.editor_zoom;
        let color_scheme = config.color_scheme.clone();
        let reading_colors = config.reading_colors.clone();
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
            font: RefCell::new(font),
            editor_font: RefCell::new(editor_font),
            editor_zoom: Cell::new(editor_zoom),
            mono: RefCell::new(None),
            mono_settings: RefCell::new(None),
            mono_handler: RefCell::new(None),
            schemes,
            scheme: RefCell::new(None),
            color_scheme: RefCell::new(color_scheme),
            reading_colors: RefCell::new(reading_colors),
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
        let font = self.font.borrow().clone();
        let css = css_with_mono(
            self.scale.get(),
            font.as_deref(),
            mono.as_deref(),
            self.opacity.get(),
            self.editor_zoom.get(),
            self.ui_text_size.get(),
        );
        self.provider.load_from_string(&css);
    }

    /// Replace the interface font override; `None` follows the desktop.
    pub fn set_font(&self, font: Option<&str>) {
        *self.font.borrow_mut() = font.map(str::to_string);
        self.reload();
    }

    /// Replace the editor font override; `None` follows the desktop's
    /// monospace setting.
    pub fn set_editor_font(&self, font: Option<&str>) {
        *self.editor_font.borrow_mut() = font.map(str::to_string);
        self.reload();
    }

    pub fn scale(&self) -> f64 {
        self.scale.get()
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

    /// Set the window opacity and regenerate the stylesheet, so every window
    /// follows at once. The caller decides whether to persist it.
    pub fn set_opacity(&self, opacity: f64) {
        if (opacity - self.opacity.get()).abs() < f64::EPSILON {
            return;
        }
        self.opacity.set(opacity);
        self.reload();
        let background = tokens::BG;
        crate::log!(
            "opacity",
            "{opacity:.2}: window background alpha({background}, {opacity:.2})"
        );
    }

    pub fn editor_zoom(&self) -> f64 {
        self.editor_zoom.get()
    }

    /// The preview page's stylesheet for the current colours, fonts and sizes.
    pub fn preview_theme(&self) -> gt_core::markdown::PageTheme {
        preview::page_theme(self)
    }

    /// The page theme and backdrop for Markdown rendered in its own viewport.
    pub fn rendered_theme(&self) -> gt_core::markdown::PageTheme {
        preview::rendered_theme(self)
    }

    pub fn rendered_background(&self) -> gtk::gdk::RGBA {
        preview::rendered_background(self)
    }

    /// The interface family, following the config override or the desktop.
    pub(crate) fn interface_family(&self) -> Option<String> {
        self.font.borrow().clone().or_else(desktop_ui_family)
    }

    /// The editor's monospace family, following the config and desktop.
    pub(crate) fn mono_family(&self) -> Option<String> {
        self.effective_mono()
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

    pub fn reading_colors(&self) -> String {
        self.reading_colors.borrow().clone()
    }

    pub fn reading(&self) -> scheme::Reading {
        scheme::Reading::from_config(&self.reading_colors.borrow())
    }

    /// The error, warning and accent colours for diagnostics, moved to WCAG
    /// AA against the editor's own background. In a reading scheme that is
    /// the fixed gray or paper base; otherwise it is the theme's background.
    pub fn diagnostic_palette(&self) -> (scheme::Rgb, scheme::Rgb, scheme::Rgb) {
        let dark = adw::StyleManager::default().is_dark();
        let theme = scheme::read_theme(&theme::noctalia_path(), dark)
            .unwrap_or_else(|| scheme::fallback(dark));
        let background = self
            .reading()
            .base()
            .map(|(background, _)| background)
            .unwrap_or(theme.bg);
        (
            theme
                .error_bg
                .with_contrast(background, scheme::AA_CONTRAST),
            theme
                .warning_bg
                .with_contrast(background, scheme::AA_CONTRAST),
            theme.accent.with_contrast(background, scheme::AA_CONTRAST),
        )
    }

    /// Switch between theme colours and the fixed reading schemes. `theme`
    /// restores `color_scheme`; `gray` and `paper` ignore it until then.
    pub fn set_reading_colors(&self, value: &str) {
        if self.reading_colors.borrow().as_str() == value {
            return;
        }
        self.reading_colors.replace(value.to_string());
        self.reload_scheme();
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

    /// The installed schemes as `(id, display name)`, sorted by name. Every
    /// generated scheme is filtered out: "Follow desktop" is the theme entry,
    /// and Reading Colours owns the reading ones.
    pub fn scheme_ids(&self) -> Vec<(String, String)> {
        let mut schemes: Vec<(String, String)> = self
            .schemes
            .scheme_ids()
            .into_iter()
            .filter(|id| !scheme::is_generated(id))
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
    /// The two reading schemes are generated even then: their base colours are
    /// fixed and only the syntax hues come from the theme, which falls back to
    /// the built-in Adwaita roles.
    fn reload_scheme(&self) {
        let dark = adw::StyleManager::default().is_dark();
        let chosen = self.color_scheme.borrow().clone();
        let reading = self.reading();
        let theme = scheme::read_theme(&theme::noctalia_path(), dark);
        let mut wrote = false;
        let mut scheme = None;

        if let Some(dir) = style_dir() {
            if let Some(theme) = &theme {
                let path = dir.join("gimbal.xml");
                match scheme::write(&path, &scheme::render(theme, dark)) {
                    Ok(()) => wrote = true,
                    Err(error) => {
                        crate::log!("scheme", "cannot write {}: {error}", path.display())
                    }
                }
            }
            if reading.is_reading() {
                let theme = theme.unwrap_or_else(|| scheme::fallback(dark));
                for variant in [scheme::Reading::Gray, scheme::Reading::Paper] {
                    let id = variant.id().expect("a reading scheme id");
                    let path = dir.join(format!("{id}.xml"));
                    match scheme::write(&path, &scheme::render_reading(&theme, dark, variant)) {
                        Ok(()) => wrote = true,
                        Err(error) => {
                            crate::log!("scheme", "cannot write {}: {error}", path.display())
                        }
                    }
                }
            }
        }

        if wrote {
            self.schemes.force_rescan();
        }

        if let Some(id) = reading.id() {
            scheme = self.schemes.scheme(id);
            match scheme.as_ref() {
                Some(scheme) => crate::log!(
                    "scheme",
                    "reading colours {} ({:?}): applied {:?}",
                    reading.name(),
                    self.reading_colors.borrow(),
                    scheme.id()
                ),
                None => crate::log!("scheme", "no generated reading scheme {id}; falling back"),
            }
        } else if chosen == FOLLOW_DESKTOP {
            match &theme {
                Some(_) => {
                    if wrote {
                        scheme = self.schemes.scheme(scheme::SCHEME_ID);
                        crate::log!(
                            "scheme",
                            "regenerated the theme scheme and applied {:?}",
                            scheme.as_ref().map(|scheme| scheme.id())
                        );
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
            .borrow()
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

fn desktop_ui_family() -> Option<String> {
    let settings = gtk::Settings::default()?;
    let name = settings.gtk_font_name()?;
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
