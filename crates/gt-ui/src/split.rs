// SPDX-License-Identifier: GPL-3.0-or-later
// From gimbal-files 7a56702: crates/fm-ui/src/split.rs
//! The split view's tiles and pixel rules.
//!
//! Ported from gimbal-files 7a56702 `crates/fm-ui/src/split.rs`, generalised
//! from two columns to n. The pure functions at the top decide the columns'
//! widths, the tiles' heights and where the body scrolls; [`SplitView`] draws
//! them with Gimbal Text's tokens. Dragging, borders, animations and pinned
//! short columns are M2c2.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;

use crate::header::tab_content;
use crate::look::tokens::{GAP_2XL, GAP_L, GAP_S, scaled};
use crate::window::{EditorWindow, TabView};
use gt_core::command::{Caller, Invocation};
use gt_core::workspace::{Columns, GroupId, Heights, TabId, Width};

/// The narrowest a column may be: about 60 monospace characters at the
/// default editor size. At `TEXT_EDITOR` 16 px a monospace glyph averages
/// 0.6 em (9.6 px), so 60 × 9.6 = 576 design px.
pub const TILE_MIN_W: f64 = 576.0;

pub fn tile_min_width(scale: f64) -> i32 {
    scaled(TILE_MIN_W, scale)
}

/// One column's tiles' slot heights, in pixels, and the body's content size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub widths: Vec<i32>,
    pub heights: Vec<Vec<i32>>,
    pub content_w: i32,
    pub content_h: i32,
    pub scroll_x: bool,
    pub scroll_y: bool,
}

/// The pixel layout for `columns` in a visible body `view_w` × `view_h`.
///
/// When every column can be its minimum width, they share the width equally;
/// otherwise each is exactly the minimum and the body scrolls sideways.
/// A column's tiles share the visible height equally; past two tiles each
/// stays at half the visible height and the body scrolls vertically. In
/// M2c1 the whole body scrolls as one, as the brief says.
pub fn geometry(columns: &Columns, view_w: i32, view_h: i32, scale: f64) -> Geometry {
    let count = columns.len().max(1);
    let inset = scaled(GAP_2XL, scale);
    let gutter = scaled(GAP_L, scale);
    let inner_w = (view_w - 2 * inset).max(1);
    let minimum = tile_min_width(scale);
    let needed = count as i32 * minimum + (count as i32 - 1) * gutter;

    let (mut widths, scroll_x) = if needed <= inner_w {
        let available = (inner_w - (count as i32 - 1) * gutter).max(1);
        let each = (available / count as i32).max(1);
        (vec![each; count], false)
    } else {
        (vec![minimum; count], true)
    };
    let total: i32 = widths.iter().sum::<i32>() + (count as i32 - 1) * gutter;
    if let Some(last) = widths.last_mut() {
        *last += (inner_w - total).max(0);
    }

    let inner_h = (view_h - inset).max(1);
    let heights: Vec<Vec<i32>> = columns
        .iter()
        .map(|column| {
            let tiles = column.len().max(1);
            let available = (inner_h - (tiles as i32 - 1) * gutter).max(1);
            let mut each = (available / tiles as i32).max(1);
            if tiles > 2 {
                each = each.max(inner_h / 2);
            }
            vec![each; tiles]
        })
        .collect();

    let content_h = heights
        .iter()
        .map(|column| column.iter().sum::<i32>() + (column.len().saturating_sub(1) as i32) * gutter)
        .max()
        .unwrap_or(0)
        + inset;
    let content_w = if scroll_x {
        2 * inset + count as i32 * minimum + (count as i32 - 1) * gutter
    } else {
        view_w.max(1)
    };

    Geometry {
        widths,
        heights,
        content_w,
        content_h,
        scroll_x,
        scroll_y: content_h > view_h,
    }
}

/// One tab's widgets for a tile.
pub struct TileInfo {
    pub id: TabId,
    pub title: String,
    pub modified: bool,
    pub admin: bool,
    pub scroller: gtk::ScrolledWindow,
}

struct Tile {
    id: TabId,
    /// The tab's title, kept here so a focus log and a retitle can name it
    /// without reaching back into the window.
    title: RefCell<String>,
    slot: gtk::Box,
    frame: gtk::Box,
    pill: gtk::CenterBox,
    scroller: gtk::ScrolledWindow,
}

/// The split's visible widget: the columns, their tiles and the add-column
/// button in a reserved strip at the right.
pub struct SplitView {
    root: gtk::Box,
    scroller: gtk::ScrolledWindow,
    add: gtk::Button,
    canvas: gtk::Box,
    columns: RefCell<Columns>,
    tiles: RefCell<Vec<Tile>>,
    scale: Cell<f64>,
    ui: Weak<EditorWindow>,
    adjusting: Cell<bool>,
    focused: Cell<Option<TabId>>,
    pending_scroll: Cell<Option<TabId>>,
    scroll_idle: Cell<bool>,
}

impl SplitView {
    pub fn new(
        ui: &Rc<EditorWindow>,
        _id: GroupId,
        infos: Vec<TileInfo>,
        columns: &Columns,
        _heights: &[Heights],
        _widths: &[Width],
        scale: f64,
    ) -> Rc<Self> {
        let gutter = scaled(GAP_L, scale);
        let canvas = gtk::Box::new(gtk::Orientation::Horizontal, gutter);
        canvas.add_css_class("gl-split-canvas");
        canvas.set_valign(gtk::Align::Start);
        // The button lives beside the scroller, not over it: the scroller's
        // width is already the body minus the button's width and one `gap-s`,
        // so no pill or tile can ever slide under it, scrolled or not.
        let root = gtk::Box::new(gtk::Orientation::Horizontal, scaled(GAP_S, scale));
        root.add_css_class("gl-split");
        root.set_hexpand(true);
        root.set_vexpand(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-split-scroll");
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_width(false);
        scroller.set_propagate_natural_height(false);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&canvas));
        root.append(&scroller);

        let add = gtk::Button::new();
        add.add_css_class("gl-icon-button");
        add.add_css_class("gl-split-add");
        add.set_valign(gtk::Align::Start);
        add.set_tooltip_text(Some("Add Column"));
        add.update_property(&[gtk::accessible::Property::Label("Add Column")]);
        add.set_child(Some(&gtk::Image::from_icon_name("list-add-symbolic")));
        let weak_ui = Rc::downgrade(ui);
        add.connect_clicked(move |_| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.state()
                    .dispatch(Caller::Ui, Invocation::new("split.add-column"));
            }
        });
        root.append(&add);

        let view = Rc::new(Self {
            root,
            scroller,
            add,
            canvas,
            columns: RefCell::new(columns.clone()),
            tiles: RefCell::new(Vec::new()),
            scale: Cell::new(scale),
            ui: Rc::downgrade(ui),
            adjusting: Cell::new(false),
            // Seed a new split from its window. Later focus changes arrive
            // through set_focused, including requests made before allocation.
            focused: Cell::new(ui.focused_tab_id()),
            pending_scroll: Cell::new(None),
            scroll_idle: Cell::new(false),
        });
        view.build(infos, columns, scale);
        view.watch();
        view
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    fn build(self: &Rc<Self>, infos: Vec<TileInfo>, columns: &Columns, scale: f64) {
        let gutter = scaled(GAP_L, scale);
        let by_id: std::collections::HashMap<TabId, TileInfo> =
            infos.into_iter().map(|info| (info.id, info)).collect();
        for column in columns {
            let column_box = gtk::Box::new(gtk::Orientation::Vertical, gutter);
            column_box.add_css_class("gl-split-column");
            column_box.set_valign(gtk::Align::Start);
            for id in column {
                let Some(info) = by_id.get(id) else {
                    continue;
                };
                let (slot, frame, pill, scroller) = self.make_tile(info, scale);
                column_box.append(&slot);
                self.tiles.borrow_mut().push(Tile {
                    id: *id,
                    title: RefCell::new(info.title.clone()),
                    slot,
                    frame,
                    pill,
                    scroller,
                });
            }
            self.canvas.append(&column_box);
        }
    }

    fn make_tile(
        self: &Rc<Self>,
        info: &TileInfo,
        scale: f64,
    ) -> (gtk::Box, gtk::Box, gtk::CenterBox, gtk::ScrolledWindow) {
        let slot = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
        slot.add_css_class("gl-tile-slot");
        slot.set_valign(gtk::Align::Start);

        let pill = gtk::CenterBox::new();
        pill.add_css_class("gl-pill");
        pill.add_css_class("gl-tile-pill");
        pill.set_valign(gtk::Align::Center);
        pill.set_tooltip_text(Some(&info.title));
        pill.update_property(&[gtk::accessible::Property::Label(info.title.as_str())]);
        crate::log!("split", "tile pill \"{}\"", info.title);
        let view = TabView {
            title: info.title.clone(),
            active: false,
            modified: info.modified,
            admin: info.admin,
        };
        pill.set_center_widget(Some(&tab_content(&view, 28)));
        let close = gtk::Button::new();
        close.add_css_class("gl-pill-close");
        close.set_valign(gtk::Align::Center);
        close.set_tooltip_text(Some("Close Tile"));
        close.update_property(&[gtk::accessible::Property::Label("Close Tile")]);
        close.set_child(Some(&gtk::Image::from_icon_name("window-close-symbolic")));
        let weak_ui = self.ui.clone();
        let id = info.id;
        close.connect_clicked(move |_| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.close_view(id);
            }
        });
        pill.set_end_widget(Some(&close));

        let click = gtk::GestureClick::new();
        click.set_button(1);
        let weak_ui = self.ui.clone();
        click.connect_released(move |_, _, _, _| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.focus_view(id);
            }
        });
        pill.add_controller(click);

        let middle = gtk::GestureClick::new();
        middle.set_button(2);
        let weak_ui = self.ui.clone();
        middle.connect_released(move |_, _, _, _| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.close_view(id);
            }
        });
        pill.add_controller(middle);

        let right = gtk::GestureClick::new();
        right.set_button(3);
        let weak_ui = self.ui.clone();
        let anchor = slot.clone().upcast::<gtk::Widget>();
        right.connect_pressed(move |_, _, x, y| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.tile_menu(id, &anchor, x, y);
            }
        });
        pill.add_controller(right);

        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("gl-tile");
        frame.set_hexpand(true);
        frame.set_vexpand(true);
        let scroller = info.scroller.clone();
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        frame.append(&scroller);
        slot.append(&pill);
        slot.append(&frame);
        (slot, frame, pill, scroller)
    }

    fn watch(self: &Rc<Self>) {
        for adjustment in [self.scroller.hadjustment(), self.scroller.vadjustment()] {
            let weak = Rc::downgrade(self);
            adjustment.connect_notify_local(Some("page-size"), move |_, _| {
                if let Some(view) = weak.upgrade() {
                    view.relayout();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.scroller.connect_map(move |_| {
            if let Some(view) = weak.upgrade() {
                view.relayout();
            }
        });
        let weak = Rc::downgrade(self);
        self.scroller
            .connect_notify_local(Some("width"), move |_, _| {
                if let Some(view) = weak.upgrade() {
                    view.relayout();
                }
            });
        let weak = Rc::downgrade(self);
        self.scroller
            .connect_notify_local(Some("height"), move |_, _| {
                if let Some(view) = weak.upgrade() {
                    view.relayout();
                }
            });
    }

    /// The scroller's visible size, with a fallback before the first map.
    fn viewport(&self) -> (i32, i32) {
        let width = self.scroller.hadjustment().page_size() as i32;
        let height = self.scroller.vadjustment().page_size() as i32;
        let width = if width > 0 {
            width
        } else {
            self.scroller.width().max(1)
        };
        let height = if height > 0 {
            height
        } else {
            self.scroller.height().max(1)
        };
        (width, height)
    }

    pub fn relayout(self: &Rc<Self>) {
        if self.adjusting.replace(true) {
            return;
        }
        let (view_w, view_h) = self.viewport();
        let geometry = geometry(&self.columns.borrow(), view_w, view_h, self.scale.get());
        let columns = self.canvas.observe_children();
        for index in 0..columns.n_items() {
            let Some(column) = columns
                .item(index)
                .and_then(|item| item.downcast::<gtk::Box>().ok())
            else {
                continue;
            };
            let width = geometry.widths.get(index as usize).copied().unwrap_or(1);
            column.set_size_request(width, -1);
            let heights = geometry
                .heights
                .get(index as usize)
                .cloned()
                .unwrap_or_default();
            let mut row = 0;
            let mut child = column.first_child();
            while let Some(widget) = child {
                let next = widget.next_sibling();
                if let Some(slot) = widget.downcast_ref::<gtk::Box>() {
                    slot.set_size_request(width, heights.get(row).copied().unwrap_or(1));
                }
                row += 1;
                child = next;
            }
        }
        let inset = scaled(GAP_2XL, self.scale.get());
        self.canvas.set_margin_start(inset);
        self.canvas.set_margin_end(inset);
        self.canvas.set_margin_bottom(inset);
        self.canvas
            .set_size_request(geometry.content_w - 2 * inset, geometry.content_h - inset);
        self.adjusting.set(false);
        crate::log!(
            "split",
            "{} columns {:?}, widths {}, body {}x{} of {}x{} ({})",
            geometry.widths.len(),
            geometry.heights.iter().map(Vec::len).collect::<Vec<_>>(),
            geometry
                .widths
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join("/"),
            geometry.content_w,
            geometry.content_h,
            view_w,
            view_h,
            match (geometry.scroll_x, geometry.scroll_y) {
                (true, true) => "scrolls both ways",
                (true, false) => "scrolls sideways",
                (false, true) => "scrolls vertically",
                (false, false) => "fits",
            }
        );
        if let Some(id) = self.focused.get() {
            self.queue_scroll_to(id);
            self.schedule_scroll_idle();
        }
        self.schedule_add_button_gap_log();
    }

    /// Log the reserved strip once the frame has allocated the button: its
    /// width is zero while the layout callback runs.
    fn schedule_add_button_gap_log(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        gtk::glib::idle_add_local_once(move || {
            if let Some(view) = weak.upgrade() {
                view.log_add_button_gap();
            }
        });
    }

    /// The reserved strip's proof for the live log: the button's allocation
    /// and the last column's visible right edge, which is the scroller's edge
    /// clamped, never the button's space.
    fn log_add_button_gap(&self) {
        let (view_w, view_h) = self.viewport();
        if view_w <= 1 {
            return;
        }
        let columns = self.columns.borrow();
        let geometry = geometry(&columns, view_w, view_h, self.scale.get());
        let inset = scaled(GAP_2XL, self.scale.get());
        let scroll = self.scroller.hadjustment().value();
        let content_right = (geometry.content_w - inset) as f64;
        let visible_end = (content_right - scroll).clamp(0.0, f64::from(view_w));
        // The button is the root box's second child, one `gap-s` after the
        // scroller; its width is its measured allocation.
        let button_x =
            f64::from(self.scroller.width()) + f64::from(scaled(GAP_S, self.scale.get()));
        crate::log!(
            "split",
            "add button x={:.0} w={:.0}, last column ends at {:.0}",
            button_x,
            f64::from(self.add.width()),
            visible_end
        );
    }

    pub fn set_focused(self: &Rc<Self>, id: TabId) {
        self.focused.set(Some(id));
        let mut focused: Option<(String, usize, usize)> = None;
        for tile in self.tiles.borrow().iter() {
            if tile.id == id {
                tile.frame.add_css_class("focused");
                tile.slot.add_css_class("focused");
                let columns = self.columns.borrow();
                for (column, ids) in columns.iter().enumerate() {
                    if let Some(row) = ids.iter().position(|candidate| *candidate == id) {
                        focused = Some((tile.title.borrow().clone(), column + 1, row + 1));
                        break;
                    }
                }
            } else {
                tile.frame.remove_css_class("focused");
                tile.slot.remove_css_class("focused");
            }
        }
        if let Some((title, column, row)) = focused {
            crate::log!("split", "focused {title} (column {column}, row {row})");
        }
        self.scroll_to(id);
    }

    /// A load or a rename changed one or more tabs' names. Update the tile
    /// pills in place; the header strip refreshes itself separately.
    pub fn refresh_titles(&self, titles: &[(TabId, String, bool, bool)]) {
        for tile in self.tiles.borrow().iter() {
            let Some((_, title, modified, admin)) =
                titles.iter().find(|(id, _, _, _)| *id == tile.id)
            else {
                continue;
            };
            *tile.title.borrow_mut() = title.clone();
            tile.pill.set_tooltip_text(Some(title));
            tile.pill
                .update_property(&[gtk::accessible::Property::Label(title.as_str())]);
            tile.pill.set_center_widget(Some(&tab_content(
                &crate::window::TabView {
                    title: title.clone(),
                    active: true,
                    modified: *modified,
                    admin: *admin,
                },
                28,
            )));
            crate::log!("split", "tile pill \"{title}\"");
        }
    }

    fn scroll_to(self: &Rc<Self>, id: TabId) {
        if self.pending_scroll.get().is_some() || !self.scroll_allocated_tile(id) {
            self.queue_scroll_to(id);
        }
    }

    fn queue_scroll_to(self: &Rc<Self>, id: TabId) {
        if self.pending_scroll.replace(Some(id)).is_some() {
            self.schedule_scroll_idle();
            return;
        }
        let weak = Rc::downgrade(self);
        self.scroller.add_tick_callback(move |_, _| {
            let Some(view) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            // Focus may change again while the first layout is pending.
            if let Some(id) = view.pending_scroll.get()
                && !view.scroll_allocated_tile(id)
            {
                return gtk::glib::ControlFlow::Continue;
            }
            view.pending_scroll.set(None);
            gtk::glib::ControlFlow::Break
        });
        self.schedule_scroll_idle();
    }

    /// A tick callback only runs while the frame clock ticks. A rebuilt split
    /// can allocate and then sit idle with its scroll still pending, so try
    /// again from the main loop as well; the first attempt that sees allocated
    /// bounds wins and the other becomes a no-op.
    fn schedule_scroll_idle(self: &Rc<Self>) {
        if self.scroll_idle.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        gtk::glib::idle_add_local_once(move || {
            if let Some(view) = weak.upgrade() {
                view.scroll_idle.set(false);
                view.run_pending_scroll();
            }
        });
    }

    fn run_pending_scroll(self: &Rc<Self>) {
        let Some(id) = self.pending_scroll.get() else {
            return;
        };
        if self.scroll_allocated_tile(id) {
            self.pending_scroll.set(None);
        }
    }

    fn scroll_allocated_tile(self: &Rc<Self>, id: TabId) -> bool {
        let horizontal = self.scroller.hadjustment();
        let vertical = self.scroller.vadjustment();
        let inset = scaled(GAP_2XL, self.scale.get());
        // The frame callback can run before GTK allocates the requested size.
        if !self.scroller.is_mapped()
            || horizontal.page_size() <= 0.0
            || vertical.page_size() <= 0.0
            || horizontal.upper() < f64::from(self.canvas.width_request() + 2 * inset)
            || vertical.upper() < f64::from(self.canvas.height_request() + inset)
        {
            return false;
        }
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles.iter().find(|tile| tile.id == id) else {
            return true;
        };
        let Some(bounds) = tile.slot.compute_bounds(&self.canvas) else {
            return false;
        };
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return false;
        }
        let x = f64::from(bounds.x()) + f64::from(inset);
        let right = x + f64::from(bounds.width());
        let y = f64::from(bounds.y());
        let old_x = horizontal.value();
        scroll_into(&horizontal, x, right);
        scroll_into(&vertical, y, y + f64::from(bounds.height()));
        let value = horizontal.value();
        crate::log!(
            "split",
            "scrolled to {}: x {x:.0}..{right:.0}, view {value:.0}..{:.0}",
            tile.title.borrow(),
            value + horizontal.page_size()
        );
        if value != old_x {
            self.schedule_add_button_gap_log();
        }
        true
    }

    /// Take the tab scrollers back out of the tile frames so a rebuild can
    /// put them somewhere else.
    pub fn release(self: &Rc<Self>) {
        for tile in self.tiles.borrow().iter() {
            if tile.scroller.parent().is_some() {
                tile.frame.remove(&tile.scroller);
            }
        }
        self.tiles.borrow_mut().clear();
    }
}

fn scroll_into(adjustment: &gtk::Adjustment, start: f64, end: f64) {
    let value = adjustment.value();
    let page = adjustment.page_size();
    if start < value || end - start > page {
        adjustment.set_value(start);
    } else if end > value + page {
        adjustment.set_value(end - page);
    }
}

/// The tile frame's outline comes from the look module; the only CSS this
/// file relies on is `gl-tile`, `gl-tile.focused`, `gl-tile-pill` and
/// `gl-split`.
#[cfg(test)]
mod tests {
    use super::*;

    fn columns(counts: &[usize]) -> Columns {
        let mut raw = 0u64;
        counts
            .iter()
            .map(|count| {
                (0..*count)
                    .map(|_| {
                        raw += 1;
                        TabId::from_raw(raw)
                    })
                    .collect()
            })
            .collect()
    }

    fn split_scroller(widget: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
        if widget.has_css_class("gl-split-scroll") {
            return widget.downcast_ref::<gtk::ScrolledWindow>().cloned();
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(scroller) = split_scroller(&current) {
                return Some(scroller);
            }
            child = current.next_sibling();
        }
        None
    }

    fn wait_for(condition: impl Fn() -> bool) {
        let context = gtk::glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            while context.pending() {
                context.iteration(false);
            }
            if condition() {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "split did not settle");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn assert_column_in_view(ui: &EditorWindow, column_index: u32, count: usize) {
        let scroller = split_scroller(ui.gtk_window().upcast_ref()).expect("split scroller");
        let horizontal = scroller.hadjustment();
        let viewport = scroller
            .child()
            .and_downcast::<gtk::Viewport>()
            .expect("split viewport");
        let canvas = viewport.child().expect("split canvas");
        let column = canvas
            .observe_children()
            .item(column_index)
            .and_downcast::<gtk::Box>()
            .expect("expected split column");
        let tile = column.first_child().expect("top tile");
        assert!(tile.has_css_class("focused"));
        let scale = ui.state().scale();
        let min_content = 2 * scaled(GAP_2XL, scale)
            + count as i32 * tile_min_width(scale)
            + (count as i32 - 1) * scaled(GAP_L, scale);
        wait_for(|| horizontal.upper() >= f64::from(min_content));
        assert!(horizontal.page_size() < f64::from(2 * tile_min_width(scale)));
        wait_for(|| {
            let bounds = tile.compute_bounds(&canvas).expect("allocated tile bounds");
            let start = f64::from(bounds.x()) + f64::from(canvas.margin_start());
            let end = start + f64::from(bounds.width());
            let value = horizontal.value();
            bounds.width() > 0.0 && start >= value && end <= value + horizontal.page_size()
        });
    }

    #[gtk::test]
    fn split_commands_scroll_the_focused_tile_into_view() {
        let application = adw::Application::builder()
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        application
            .register(gtk::gio::Cancellable::NONE)
            .expect("register the test application");
        let state = crate::app::State::new(&application);
        let _ = state.take_recovery();
        let ui = EditorWindow::new(&state, &application);
        state.register_window(&ui);
        ui.gtk_window().set_default_size(1024, 720);
        for _ in 1..5 {
            ui.new_tab();
        }
        for index in 0..5 {
            ui.pill_clicked(index, true, false);
        }
        state.dispatch(Caller::Ui, Invocation::new("group.split"));
        ui.present();
        assert_column_in_view(&ui, 0, 2);

        state.dispatch(Caller::Ui, Invocation::new("split.focus-right"));
        assert_column_in_view(&ui, 1, 2);
        let focused = ui.focused_tab_id();

        state.dispatch(Caller::Ui, Invocation::new("split.add-column"));
        assert_eq!(ui.focused_tab_id(), focused);
        assert_column_in_view(&ui, 1, 3);

        state.dispatch(Caller::Ui, Invocation::new("split.focus-right"));
        assert_column_in_view(&ui, 2, 3);
        state.dispatch(Caller::Ui, Invocation::new("split.focus-left"));
        assert_eq!(ui.focused_tab_id(), focused);
        assert_column_in_view(&ui, 1, 3);
        ui.gtk_window().destroy();
    }

    #[test]
    fn three_columns_share_the_width_when_they_fit() {
        let columns = columns(&[1, 1, 1]);
        let layout = geometry(&columns, 2000, 1000, 1.0);
        assert!(!layout.scroll_x);
        assert_eq!(layout.widths.len(), 3);
        assert!(layout.widths.iter().all(|width| *width >= 576));
        assert_eq!(
            layout.widths.iter().sum::<i32>() + 2 * scaled(GAP_L, 1.0) + 2 * scaled(GAP_2XL, 1.0),
            2000
        );
        assert_eq!(layout.content_w, 2000);
    }

    #[test]
    fn narrow_bodies_scroll_sideways_at_the_minimum() {
        let columns = columns(&[1, 1, 1]);
        let layout = geometry(&columns, 1200, 800, 1.0);
        assert!(layout.scroll_x);
        assert_eq!(layout.widths, vec![576, 576, 576]);
        assert_eq!(
            layout.content_w,
            2 * scaled(GAP_2XL, 1.0) + 3 * 576 + 2 * scaled(GAP_L, 1.0)
        );
    }

    #[test]
    fn a_column_past_two_tiles_stays_at_half_the_height() {
        let columns = columns(&[3, 1]);
        let layout = geometry(&columns, 2000, 1000, 1.0);
        let inner_h = 1000 - scaled(GAP_2XL, 1.0);
        assert_eq!(layout.heights[0], vec![inner_h / 2; 3]);
        assert!(layout.scroll_y);
        assert!(!layout.scroll_x);
    }

    #[test]
    fn two_tiles_share_the_visible_height() {
        let columns = columns(&[2, 2]);
        let layout = geometry(&columns, 2000, 1000, 1.0);
        let inner_h = 1000 - scaled(GAP_2XL, 1.0);
        let each = (inner_h - scaled(GAP_L, 1.0)) / 2;
        assert_eq!(layout.heights[0], vec![each, each]);
        assert!(!layout.scroll_y);
    }

    #[test]
    fn the_minimum_scales_with_the_interface() {
        assert_eq!(tile_min_width(1.0), 576);
        assert_eq!(tile_min_width(2.0), 1152);
    }
}
