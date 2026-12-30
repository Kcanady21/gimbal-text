// SPDX-License-Identifier: GPL-3.0-or-later
//! The Markdown preview: a WebKit view beside its document
//! (`markdown.preview`), or in the document's own viewport in place of the
//! editor (`markdown.render`).
//!
//! The page is rendered by `gt-core::markdown`, coloured here with
//! GtkSourceView's own tags, and reloaded after a 200 ms debounce. The app
//! drives scroll sync through WebKit's `evaluate_javascript`; page content
//! itself has JavaScript disabled (`enable-javascript-markup` false), which is
//! the split WebKit documents for exactly this case.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use sourceview5::prelude::*;
use webkit6::prelude::*;

use crate::look::Look;
use crate::window::Document;
use gt_core::markdown;

/// The script message an in-place page reports its top line with, and the
/// isolated world its reporter runs in. The page's own content can neither run
/// a script nor reach this world.
const TOP_LINE_MESSAGE: &str = "gimbalTopLine";
const SCRIPT_WORLD: &str = "gimbal";

/// The source line of the block at the top of the page, 1-based.
const TOP_LINE_JS: &str = "(() => { let line = 1; \
if (window.scrollY <= 0) return line; \
for (const el of document.querySelectorAll('[data-line]')) { \
if (el.getBoundingClientRect().top > 4) break; \
const value = parseInt(el.getAttribute('data-line'), 10); \
if (Number.isFinite(value)) line = value; } \
return line; })()";

/// How long a page nobody can see keeps its WebKit process.
const REST_AFTER: Duration = Duration::from_secs(60);

/// What a page needs when it stands in for its document's editor.
struct InPlace {
    /// The source line at the top of the page now.
    top_line: Cell<u32>,
    /// `top_line` just after the page opened at the editor's own place, so
    /// leaving an unscrolled page leaves the editor exactly where it was.
    /// `None` when the page opened at a line of its own (a restored session).
    entry_line: Cell<Option<u32>>,
    /// Cleared once the reader has moved a page that then rested.
    follows_editor: Cell<bool>,
    /// The first load has put the page at its starting line.
    settled: Cell<bool>,
    on_moved: Box<dyn Fn()>,
}

/// A preview's file, and what follows from where that is.
struct SourceFile {
    path: PathBuf,
    title: String,
    tooltip: String,
    /// The file's folder, which links and pictures in the page start from.
    base_uri: String,
}

impl SourceFile {
    fn new(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let base_uri = gio::File::for_path(folder_of(&path)).uri();
        Self {
            title: format!("Preview: {name}"),
            tooltip: path.display().to_string(),
            base_uri: format!("{}/", base_uri.trim_end_matches('/')),
            path,
        }
    }
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or_else(|| Path::new("/"))
}

/// The live preview of one Markdown document.
pub struct PreviewTile {
    id: u64,
    source: Weak<Document>,
    view: Weak<crate::window::Tab>,
    file: RefCell<SourceFile>,
    scroller: gtk::ScrolledWindow,
    web: webkit6::WebView,
    look: Rc<Look>,
    highlighter: Highlighter,
    render_timer: RefCell<Option<gtk::glib::SourceId>>,
    scroll_timer: RefCell<Option<gtk::glib::SourceId>>,
    buffer_handler: RefCell<Option<gtk::glib::SignalHandlerId>>,
    scroll_handler: RefCell<Option<gtk::glib::SignalHandlerId>>,
    pending_scroll: Rc<Cell<Option<f64>>>,
    pending_line: Cell<Option<u32>>,
    /// The line at the top of a preview beside its file, as the page says.
    seen_line: Cell<Option<u32>>,
    last_line: Cell<Option<u32>>,
    loading: Cell<bool>,
    /// The process has a page loaded, which may be scrolled.
    loaded: Cell<bool>,
    /// The page has no WebKit process, and its view is not in the window: it
    /// was never on screen, it rests while nobody can see it, or it was let
    /// go of.
    asleep: Rc<Cell<bool>>,
    rest_timer: RefCell<Option<gtk::glib::SourceId>>,
    /// Set for a page in the document's own viewport.
    in_place: Option<InPlace>,
}

impl PreviewTile {
    /// A preview tile beside `source`, following its scrolling. `path` is the
    /// document's file. The document itself has none until it has loaded, and
    /// a restored preview is made before that.
    pub fn new(
        id: u64,
        source: &Rc<crate::window::Tab>,
        path: PathBuf,
        look: Rc<Look>,
        on_open_markdown: impl Fn(PathBuf) + 'static,
    ) -> Rc<Self> {
        Self::build(id, source, path, look, None, on_open_markdown)
    }

    /// A page for `source`'s own viewport. It opens at `line`, or where the
    /// editor is; `on_moved` runs whenever its top line changes.
    pub fn in_place(
        source: &Rc<crate::window::Tab>,
        look: Rc<Look>,
        line: Option<u32>,
        on_open_markdown: impl Fn(PathBuf) + 'static,
        on_moved: impl Fn() + 'static,
    ) -> Rc<Self> {
        let start = line.unwrap_or_else(|| source.top_line()).max(1);
        let place = InPlace {
            top_line: Cell::new(start),
            entry_line: Cell::new(None),
            follows_editor: Cell::new(line.is_none()),
            settled: Cell::new(false),
            on_moved: Box::new(on_moved),
        };
        let path = source.document().path();
        let path = path.unwrap_or_else(|| PathBuf::from("Untitled.md"));
        let page = Self::build(
            source.id(),
            source,
            path,
            look,
            Some(place),
            on_open_markdown,
        );
        page.pending_line.set(Some(start));
        page
    }

    fn build(
        id: u64,
        source: &Rc<crate::window::Tab>,
        source_path: PathBuf,
        look: Rc<Look>,
        in_place: Option<InPlace>,
        on_open_markdown: impl Fn(PathBuf) + 'static,
    ) -> Rc<Self> {
        let document = source.document();

        let session = webkit6::NetworkSession::new_ephemeral();
        let settings = webkit6::Settings::new();
        settings.set_enable_javascript(true);
        // The app's evaluation stays available; the page's own scripts do not.
        settings.set_enable_javascript_markup(false);
        settings.set_enable_webgl(false);
        settings.set_enable_media(false);
        settings.set_enable_media_stream(false);
        settings.set_enable_webrtc(false);
        settings.set_enable_page_cache(false);
        settings.set_enable_html5_database(false);
        settings.set_enable_html5_local_storage(false);
        settings.set_enable_developer_extras(cfg!(debug_assertions));
        settings.set_media_playback_requires_user_gesture(true);
        let scripts = webkit6::UserContentManager::new();
        scripts.register_script_message_handler(TOP_LINE_MESSAGE, Some(SCRIPT_WORLD));
        scripts.add_script(&webkit6::UserScript::for_world(
            &format!(
                "(() => {{ let queued = false; addEventListener('scroll', () => {{ \
if (queued) return; queued = true; requestAnimationFrame(() => {{ queued = false; \
window.webkit.messageHandlers.{TOP_LINE_MESSAGE}.postMessage({TOP_LINE_JS}); }}); \
}}, {{ passive: true }}); }})();"
            ),
            webkit6::UserContentInjectedFrames::TopFrame,
            webkit6::UserScriptInjectionTime::End,
            SCRIPT_WORLD,
            &[],
            &[],
        ));
        let web = webkit6::WebView::builder()
            .settings(&settings)
            .network_session(&session)
            .user_content_manager(&scripts)
            .build();
        web.add_css_class("gl-preview-web");

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-preview");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Never);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        if in_place.is_none() {
            scroller.set_tooltip_text(Some("Markdown preview"));
        }

        let pending_scroll = Rc::new(Cell::new(None));
        let tile = Rc::new(Self {
            id,
            source: Rc::downgrade(&document),
            view: Rc::downgrade(source),
            file: RefCell::new(SourceFile::new(source_path)),
            scroller,
            web: web.clone(),
            look,
            highlighter: Highlighter::default(),
            render_timer: RefCell::new(None),
            scroll_timer: RefCell::new(None),
            buffer_handler: RefCell::new(None),
            scroll_handler: RefCell::new(None),
            pending_scroll: pending_scroll.clone(),
            pending_line: Cell::new(None),
            seen_line: Cell::new(None),
            last_line: Cell::new(None),
            loading: Cell::new(false),
            loaded: Cell::new(false),
            asleep: Rc::new(Cell::new(true)),
            rest_timer: RefCell::new(None),
            in_place,
        });

        let weak = Rc::downgrade(&tile);
        scripts.connect_script_message_received(Some(TOP_LINE_MESSAGE), move |_, line| {
            if let Some(tile) = weak.upgrade() {
                tile.note_top_line(line.to_int32());
            }
        });

        let weak = Rc::downgrade(&tile);
        let handler = document.buffer().connect_changed(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.schedule_render(200);
            }
        });
        *tile.buffer_handler.borrow_mut() = Some(handler);

        // A page in place of the editor scrolls on its own.
        if tile.in_place.is_none() {
            let weak = Rc::downgrade(&tile);
            let adjustment = source.scroller().vadjustment();
            let handler = adjustment.connect_value_changed(move |_| {
                if let Some(tile) = weak.upgrade() {
                    // The editor moved on while the preview was out of sight:
                    // it comes back there, not where it was left.
                    if !tile.scroller.is_mapped() {
                        tile.seen_line.set(None);
                        tile.pending_line.set(None);
                    }
                    tile.schedule_scroll_sync(40);
                }
            });
            *tile.scroll_handler.borrow_mut() = Some(handler);
        }

        let weak = Rc::downgrade(&tile);
        // The view comes as the handler's first argument. A handler that held
        // the view itself would keep it, and its WebKit process, for ever.
        web.connect_decide_policy(move |web, decision, kind| {
            let Some(tile) = weak.upgrade() else {
                decision.ignore();
                return true;
            };
            if kind != webkit6::PolicyDecisionType::NavigationAction {
                decision.ignore();
                return true;
            }
            let Some(navigation) = decision
                .downcast_ref::<webkit6::NavigationPolicyDecision>()
                .and_then(|navigation| navigation.navigation_action())
            else {
                decision.ignore();
                return true;
            };
            let Some(request) = navigation.request() else {
                decision.ignore();
                return true;
            };
            let uri = request.uri().map(|uri| uri.to_string()).unwrap_or_default();
            if uri.is_empty() {
                decision.ignore();
                return true;
            }
            if tile.loading.get()
                && (tile.is_base(&uri) || uri.starts_with("about:") || uri.starts_with("data:"))
            {
                decision.use_();
                return true;
            }
            if tile.allow_in_page(&uri) {
                decision.use_();
                return true;
            }
            if let Some(path) = local_markdown(&uri)
                && path != tile.source_path()
            {
                decision.ignore();
                on_open_markdown(path);
                return true;
            }
            if uri.starts_with("http://")
                || uri.starts_with("https://")
                || uri.starts_with("mailto:")
            {
                decision.ignore();
                let launcher = gtk::UriLauncher::new(&uri);
                launcher.launch(
                    web.root()
                        .and_then(|root| root.downcast::<gtk::Window>().ok())
                        .as_ref(),
                    None::<&gio::Cancellable>,
                    move |result| {
                        if let Err(error) = result {
                            crate::log!("preview", "cannot open {uri}: {error}");
                        }
                    },
                );
                return true;
            }
            decision.ignore();
            true
        });

        let pending = pending_scroll;
        let weak = Rc::downgrade(&tile);
        web.connect_load_changed(move |web, event| {
            if event != webkit6::LoadEvent::Finished {
                return;
            }
            let Some(tile) = weak.upgrade() else {
                return;
            };
            // Ending the process ends a load in flight too.
            if tile.asleep.get() {
                return;
            }
            tile.loading.set(false);
            tile.loaded.set(true);
            web.evaluate_javascript(
                "Array.from(document.images).map((image) => { \
const src = image.getAttribute('src'); \
return src ? (image.complete ? 'loaded' : 'pending') + ':' + src : 'blocked:alt-only'; \
}).join(', ')",
                None,
                None,
                None::<&gio::Cancellable>,
                move |result| {
                    if let Ok(value) = result {
                        crate::log!("preview", "images: {}", value.to_string());
                    }
                },
            );
            if let Some(y) = pending.take() {
                let script = format!("window.scrollTo(0, {y:.1});");
                web.evaluate_javascript(&script, None, None, None::<&gio::Cancellable>, |_| {});
            }
            tile.resync_scroll();
            tile.settle();
        });

        // Each page costs a WebKit process, and one that is resized often
        // grows to hundreds of MB of graphics memory. So only a page on
        // screen has one, and for a little while after.
        let weak = Rc::downgrade(&tile);
        tile.scroller.connect_map(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.wake();
            }
        });
        let weak = Rc::downgrade(&tile);
        tile.scroller.connect_unmap(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.rest_later();
            }
        });
        tile
    }

    /// The page is on screen: draw it, unless it still is.
    fn wake(self: &Rc<Self>) {
        if let Some(timer) = self.rest_timer.take() {
            timer.remove();
        }
        if !self.asleep.replace(false) {
            return;
        }
        // The view goes into the window only after its process was asked for.
        // One that starts for a view on screen, which has no size yet or is
        // still changing it, draws a single frame and then waits for ever
        // (WebKitGTK 2.54.3): the page shows, but never hears of scrolling.
        self.render_now();
        let weak = Rc::downgrade(self);
        gtk::glib::idle_add_local_once(move || {
            if let Some(tile) = weak.upgrade()
                && !tile.asleep.get()
                && tile.web.parent().is_none()
            {
                // The empty scroller holds the keyboard for the page.
                let focused = tile.scroller.is_focus();
                tile.scroller.set_child(Some(&tile.web));
                if focused {
                    tile.web.grab_focus();
                }
            }
        });
    }

    fn rest_later(self: &Rc<Self>) {
        if self.asleep.get() {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = gtk::glib::timeout_add_local_once(REST_AFTER, move || {
            if let Some(tile) = weak.upgrade() {
                tile.rest_timer.take();
                tile.rest();
            }
        });
        if let Some(old) = self.rest_timer.replace(Some(timer)) {
            old.remove();
        }
    }

    /// End the WebKit process of a page nobody can see. [`Self::wake`] draws
    /// it again at the same line.
    pub fn rest(&self) {
        if self.asleep.replace(true) {
            return;
        }
        self.loading.set(false);
        self.loaded.set(false);
        if let Some(place) = &self.in_place {
            if self.line_to_return_to().is_some() {
                place.follows_editor.set(false);
            }
            place.settled.set(false);
            self.pending_line.set(Some(place.top_line.get()));
        } else if self.pending_line.get().is_none() {
            self.pending_line.set(self.seen_line.get());
        }
        self.scroller.set_child(None::<&gtk::Widget>);
        self.web.terminate_web_process();
        crate::log!("preview", "{} rests", self.title());
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn title(&self) -> String {
        self.file.borrow().title.clone()
    }

    pub fn tooltip(&self) -> String {
        self.file.borrow().tooltip.clone()
    }

    pub fn scroller(&self) -> gtk::ScrolledWindow {
        self.scroller.clone()
    }

    /// End a page that's no longer shown. Its WebKit process would otherwise
    /// live for as long as anything holds the view, and GTK does so until its
    /// next frame, which never comes in a window that has just closed.
    pub fn release(&self) {
        self.asleep.set(true);
        self.scroller.set_child(None::<&gtk::Widget>);
        self.web.terminate_web_process();
    }

    #[cfg(test)]
    pub fn web(&self) -> webkit6::WebView {
        self.web.clone()
    }

    /// Until the view is in the window, its scroller stands in for it.
    pub fn grab_focus(&self) {
        if self.web.parent().is_some() {
            self.web.grab_focus();
        } else {
            self.scroller.grab_focus();
        }
    }

    pub fn has_focus(&self) -> bool {
        self.web.has_focus() || self.scroller.has_focus()
    }

    /// Run `focused` when the page takes the keyboard focus, by a click say.
    pub fn connect_focused(&self, focused: impl Fn() + 'static) {
        let controller = gtk::EventControllerFocus::new();
        controller.connect_enter(move |_| focused());
        self.web.add_controller(controller);
    }

    /// The source line at the top of an in-place page, 1-based.
    pub fn top_line(&self) -> u32 {
        self.in_place
            .as_ref()
            .map_or(1, |place| place.top_line.get())
    }

    /// The first load is done and the page is at its starting line.
    #[cfg(test)]
    pub fn is_settled(&self) -> bool {
        self.in_place
            .as_ref()
            .is_some_and(|place| place.settled.get())
    }

    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        self.loading.get()
    }

    /// The page is loaded.
    #[cfg(test)]
    pub fn is_drawn(&self) -> bool {
        self.loaded.get() && !self.loading.get()
    }

    #[cfg(test)]
    pub fn seen_line(&self) -> Option<u32> {
        self.seen_line.get()
    }

    /// It has no process, or it is about to lose it.
    #[cfg(test)]
    pub fn rests(&self) -> (bool, bool) {
        (self.asleep.get(), self.rest_timer.borrow().is_some())
    }

    #[cfg(test)]
    pub fn cached_blocks(&self) -> usize {
        self.highlighter.cache.borrow().len()
    }

    /// The line the editor should go to when it takes the viewport back, or
    /// `None` when the page wasn't scrolled away from the editor's place.
    pub fn line_to_return_to(&self) -> Option<u32> {
        let place = self.in_place.as_ref()?;
        let line = place.top_line.get();
        // Before the first load there is nothing the reader could have moved.
        let unmoved = place.follows_editor.get()
            && (!place.settled.get() || place.entry_line.get() == Some(line));
        (!unmoved).then_some(line)
    }

    /// Bring a source line's block to the top of the page.
    pub fn scroll_to_line(&self, line: u32) {
        self.pending_line.set(Some(line.max(1)));
        // A load in flight applies it when it finishes.
        if !self.loading.get() {
            self.resync_scroll();
        }
    }

    fn note_top_line(&self, line: i32) {
        let line = line.max(1) as u32;
        let Some(place) = &self.in_place else {
            if !self.asleep.get() && !self.loading.get() {
                self.seen_line.set(Some(line));
            }
            return;
        };
        if place.settled.get() && place.top_line.replace(line) != line {
            (place.on_moved)();
        }
    }

    /// The first load reached its starting line: from here on the page's own
    /// scrolling counts.
    fn settle(self: &Rc<Self>) {
        if self
            .in_place
            .as_ref()
            .is_none_or(|place| place.settled.get())
        {
            return;
        }
        let weak = Rc::downgrade(self);
        self.web.evaluate_javascript(
            TOP_LINE_JS,
            None,
            None,
            None::<&gio::Cancellable>,
            move |result| {
                let Some(tile) = weak.upgrade() else {
                    return;
                };
                let Some(place) = &tile.in_place else {
                    return;
                };
                if tile.asleep.get() {
                    return;
                }
                if let Ok(value) = result
                    && value.is_number()
                    && !place.settled.replace(true)
                {
                    let line = value.to_int32().max(1) as u32;
                    place.top_line.set(line);
                    if place.follows_editor.get() {
                        place.entry_line.set(Some(line));
                    }
                    crate::log!("preview", "shown in place from line {line}");
                }
            },
        );
    }

    /// Restore the preview at its document's saved line. Applying waits for
    /// the first page load.
    pub fn restore_line(&self, line: u32) {
        self.pending_line.set(Some(line.max(1)));
    }

    pub fn source_path(&self) -> PathBuf {
        self.file.borrow().path.clone()
    }

    /// Is this a preview of `document`?
    pub fn shows(&self, document: &Rc<Document>) -> bool {
        std::ptr::eq(self.source.as_ptr(), Rc::as_ptr(document))
    }

    /// The document's file is at `path` now. The reader stays where they are;
    /// the page is drawn again only when the folder changed, for its links and
    /// pictures.
    pub fn follow_to(self: &Rc<Self>, path: PathBuf) {
        let file = SourceFile::new(path);
        let moved = file.base_uri != self.file.borrow().base_uri;
        *self.file.borrow_mut() = file;
        if moved {
            self.schedule_render(0);
        }
    }

    /// Is `uri` the address the page itself is loaded under?
    fn is_base(&self, uri: &str) -> bool {
        uri.trim_end_matches('/') == self.file.borrow().base_uri.trim_end_matches('/')
    }

    /// Re-render after a theme, font, scale or zoom change.
    pub fn restyle(self: &Rc<Self>) {
        self.schedule_render(0);
    }

    fn schedule_render(self: &Rc<Self>, delay_ms: u64) {
        if let Some(source) = self.render_timer.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source =
            gtk::glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
                if let Some(tile) = weak.upgrade() {
                    *tile.render_timer.borrow_mut() = None;
                    tile.render_now();
                }
            });
        *self.render_timer.borrow_mut() = Some(source);
    }

    fn render_now(&self) {
        if self.asleep.get() {
            return;
        }
        let Some(document) = self.source.upgrade() else {
            return;
        };
        let started = Instant::now();
        let buffer = document.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let theme = if self.in_place.is_some() {
            self.web
                .set_background_color(&self.look.rendered_background());
            self.look.rendered_theme()
        } else {
            self.look.preview_theme()
        };
        let scheme = self.look.style_scheme();
        let path = self.source_path();
        let html = markdown::render_with(&text, folder_of(&path), &theme, &|code, language| {
            self.highlighter
                .highlight(&self.look, scheme.as_ref(), code, language)
        });
        self.highlighter.forget_the_rest();
        for url in markdown::remote_images(&text) {
            crate::log!("preview", "remote image blocked: {url}");
        }
        let elapsed = started.elapsed();
        crate::log!(
            "preview",
            "rendered {} bytes in {:.1} ms ({} lines, {} code block(s), scheme {:?})",
            html.len(),
            elapsed.as_secs_f64() * 1000.0,
            text.lines().count(),
            count_code_blocks(&html),
            scheme.as_ref().map(|scheme| scheme.id().to_string())
        );
        self.reload(html);
    }

    fn reload(&self, html: String) {
        let web = self.web.clone();
        let pending = self.pending_scroll.clone();
        let base = self.file.borrow().base_uri.clone();
        self.loading.set(true);
        // Nothing is there to ask yet. A question put to a process that is
        // still starting is never answered if that process is ended, and the
        // question holds the view.
        if !self.loaded.get() {
            web.load_html(&html, Some(&base));
            return;
        }
        let web_for_load = web.clone();
        let asleep = self.asleep.clone();
        web.evaluate_javascript(
            "window.scrollY || 0;",
            None,
            None,
            None::<&gio::Cancellable>,
            move |result| {
                // A load now would start a process for a page that is gone.
                if asleep.get() {
                    return;
                }
                let y = result
                    .ok()
                    .filter(|value| value.is_number())
                    .map(|value| value.to_double())
                    .unwrap_or(0.0);
                pending.set(Some(y));
                web_for_load.load_html(&html, Some(&base));
            },
        );
    }

    fn schedule_scroll_sync(self: &Rc<Self>, delay_ms: u64) {
        if let Some(source) = self.scroll_timer.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source =
            gtk::glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
                if let Some(tile) = weak.upgrade() {
                    *tile.scroll_timer.borrow_mut() = None;
                    tile.sync_scroll();
                }
            });
        *self.scroll_timer.borrow_mut() = Some(source);
    }

    fn sync_scroll(&self) {
        // Before the first load there is nothing to scroll, and see `reload`
        // for what a question then would cost. Loading ends with this call.
        if self.asleep.get() || !self.loaded.get() {
            return;
        }
        // A saved line waits for the text it is in, and for that to be drawn.
        if self.source.upgrade().is_none_or(|doc| doc.is_loading())
            || (self.in_place.is_none() && self.render_timer.borrow().is_some())
        {
            return;
        }
        let line = if let Some(line) = self.pending_line.take() {
            line
        } else if self.in_place.is_some() {
            // A re-render keeps the reader's own place.
            return;
        } else if let Some(tab) = self.view.upgrade() {
            tab.top_line()
        } else {
            return;
        };
        if self.last_line.get() == Some(line) {
            return;
        }
        self.last_line.set(Some(line));
        let script = format!(
            "(() => {{ const line = {line}; let best = null, diff = 1e9; \
if (line <= 1) {{ window.scrollTo(0, 0); return '1'; }} \
for (const el of document.querySelectorAll('[data-line]')) {{ \
const value = parseInt(el.getAttribute('data-line'), 10); \
if (!Number.isFinite(value)) continue; \
const d = Math.abs(value - line); \
if (d < diff) {{ diff = d; best = el; }} }} \
if (best) {{ best.scrollIntoView({{ block: 'start' }}); return best.getAttribute('data-line'); }} \
return null; }})()"
        );
        let web = self.web.clone();
        web.evaluate_javascript(
            &script,
            None,
            None,
            None::<&gio::Cancellable>,
            move |result| {
                let target = result
                    .ok()
                    .filter(|value| value.is_string())
                    .map(|value| value.to_string());
                crate::log!(
                    "preview",
                    "scroll sync: editor line {line}, preview target {}",
                    target.as_deref().unwrap_or("none")
                );
            },
        );
    }

    fn resync_scroll(&self) {
        self.last_line.set(None);
        self.sync_scroll();
    }

    fn allow_in_page(&self, uri: &str) -> bool {
        let Some((target, fragment)) = uri.split_once('#') else {
            return false;
        };
        if fragment.is_empty() {
            return false;
        }
        if target.is_empty() {
            return true;
        }
        self.is_base(target)
            || local_file_path(target).is_some_and(|path| path == self.source_path())
    }
}

fn local_markdown(uri: &str) -> Option<PathBuf> {
    let target = uri.split('#').next().unwrap_or(uri);
    let path = local_file_path(target)?;
    let markdown = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
        });
    markdown.then_some(path)
}

fn local_file_path(uri: &str) -> Option<PathBuf> {
    if !uri.starts_with("file:") {
        return None;
    }
    gio::File::for_uri(uri).path()
}

fn count_code_blocks(html: &str) -> usize {
    html.matches("<pre data-line=").count()
}

impl Drop for PreviewTile {
    fn drop(&mut self) {
        if let Some(source) = self.render_timer.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.scroll_timer.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.rest_timer.borrow_mut().take() {
            source.remove();
        }
        if let Some(handler) = self.buffer_handler.borrow_mut().take()
            && let Some(document) = self.source.upgrade()
        {
            document.buffer().disconnect(handler);
        }
        if let Some(handler) = self.scroll_handler.borrow_mut().take()
            && let Some(tab) = self.view.upgrade()
        {
            tab.scroller().vadjustment().disconnect(handler);
        }
    }
}

/// GtkSourceView's syntax colours for one code block, cached by text, language
/// and scheme. Only the blocks of the last render are kept: every pause while
/// typing in a block makes a new one.
#[derive(Default)]
struct Highlighter {
    cache: RefCell<HashMap<(String, String, String), String>>,
    /// What the render under way has used.
    used: RefCell<HashMap<(String, String, String), String>>,
}

impl Highlighter {
    fn highlight(
        &self,
        look: &Look,
        scheme: Option<&sourceview5::StyleScheme>,
        text: &str,
        language: Option<&str>,
    ) -> Option<String> {
        let language = language?;
        let language = sourceview5::LanguageManager::default().language(language)?;
        let scheme_id = scheme
            .map(|scheme| scheme.id().to_string())
            .unwrap_or_default();
        let key = (text.to_string(), language.id().to_string(), scheme_id);
        if let Some(html) = self.used.borrow().get(&key) {
            return Some(html.clone());
        }
        if let Some(html) = self.cache.borrow_mut().remove(&key) {
            self.used.borrow_mut().insert(key, html.clone());
            return Some(html);
        }
        let buffer = sourceview5::Buffer::new(None);
        buffer.set_highlight_syntax(true);
        buffer.set_language(Some(&language));
        buffer.set_style_scheme(scheme);
        buffer.set_text(text);
        let start = buffer.start_iter();
        let end = buffer.end_iter();
        buffer.ensure_highlight(&start, &end);
        let html = walk_tags(&start, &end);
        let _ = look;
        self.used.borrow_mut().insert(key, html.clone());
        Some(html)
    }

    /// The render is done: drop every block it didn't use.
    fn forget_the_rest(&self) {
        self.cache.replace(self.used.take());
    }
}

fn walk_tags(start: &gtk::TextIter, end: &gtk::TextIter) -> String {
    let mut out = String::new();
    let mut iter = *start;
    let mut open = false;
    let mut current = String::new();
    while iter.offset() < end.offset() {
        let style = style_at(&iter);
        if style != current {
            if open {
                out.push_str("</span>");
                open = false;
            }
            if !style.is_empty() {
                out.push_str("<span style=\"");
                out.push_str(&style);
                out.push_str("\">");
                open = true;
            }
            current = style;
        }
        let mut bytes = [0u8; 4];
        out.push_str(&markdown::escape_text(iter.char().encode_utf8(&mut bytes)));
        if !iter.forward_char() {
            break;
        }
    }
    if open {
        out.push_str("</span>");
    }
    out
}

fn style_at(iter: &gtk::TextIter) -> String {
    let mut color = None;
    let mut weight = 0;
    let mut italic = false;
    let mut underline = false;
    for tag in iter.tags() {
        if color.is_none()
            && let Some(rgba) = tag.foreground_rgba()
        {
            color = Some(format!(
                "color:#{:02x}{:02x}{:02x};",
                (rgba.red().clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.green().clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.blue().clamp(0.0, 1.0) * 255.0).round() as u8
            ));
        }
        weight = weight.max(tag.weight());
        if matches!(
            tag.style(),
            gtk::pango::Style::Italic | gtk::pango::Style::Oblique
        ) {
            italic = true;
        }
        if tag.underline() != gtk::pango::Underline::None {
            underline = true;
        }
    }
    let mut style = color.unwrap_or_default();
    if weight >= 700 {
        style.push_str("font-weight:700;");
    } else if weight >= 600 {
        style.push_str("font-weight:600;");
    }
    if italic {
        style.push_str("font-style:italic;");
    }
    if underline {
        style.push_str("text-decoration:underline;");
    }
    style
}
