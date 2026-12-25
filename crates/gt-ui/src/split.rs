// SPDX-License-Identifier: GPL-3.0-or-later
// From gimbal-files 7a56702: crates/fm-ui/src/split.rs
//! The workspace split's tiles, layout, and motion.

mod geometry;
mod input;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;

use crate::header::tab_content;
use crate::look::{
    motion,
    tokens::{GAP_S, LINE_THIN, scaled, tile_bar_height},
};
use crate::window::{EditorWindow, TabView};
use geometry::{Board, Metrics, Rect, stuck_geometry};
use gt_core::command::{Caller, Invocation};
use gt_core::workspace::{GroupId, SplitLayout, TabId};
use input::Drag;

/// One tab's widgets for a tile.
pub struct TileInfo {
    pub id: TabId,
    pub title: String,
    pub tooltip: String,
    pub modified: bool,
    pub admin: bool,
    /// `Some(rendered)` gives a Markdown file's tile its toggle.
    pub rendered: Option<bool>,
    pub body: gtk::Widget,
}

struct Tile {
    id: TabId,
    title: RefCell<String>,
    tooltip: RefCell<String>,
    slot: gtk::Box,
    frame: gtk::Box,
    bar: gtk::CenterBox,
    render: gtk::Button,
    body: gtk::Widget,
    pose: Cell<Option<Pose>>,
    slide: Cell<Option<Slide<Pose>>>,
    stuck: Cell<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    rect: Rect,
    pin: f64,
    stick: f64,
}

impl Pose {
    fn free(rect: Rect) -> Self {
        Self {
            rect,
            pin: 0.0,
            stick: 0.0,
        }
    }

    fn drawn(self, scroll: i32, metrics: Metrics) -> Rect {
        let rect = Rect {
            y: self.rect.y + blend(0, scroll, self.pin),
            ..self.rect
        };
        let stuck = stuck_geometry(rect, scroll, metrics);
        mix_rect(rect, stuck, self.stick)
    }

    fn mix(self, end: Self, progress: f64) -> Self {
        Self {
            rect: mix_rect(self.rect, end.rect, progress),
            pin: interpolate(self.pin, end.pin, progress),
            stick: interpolate(self.stick, end.stick, progress),
        }
    }
}

fn mix_rect(start: Rect, end: Rect, progress: f64) -> Rect {
    Rect {
        x: blend(start.x, end.x, progress),
        y: blend(start.y, end.y, progress),
        w: blend(start.w, end.w, progress),
        h: blend(start.h, end.h, progress),
    }
}

fn blend(start: i32, end: i32, progress: f64) -> i32 {
    interpolate(f64::from(start), f64::from(end), progress).round() as i32
}

fn interpolate(start: f64, end: f64, progress: f64) -> f64 {
    start + (end - start) * progress
}

#[derive(Clone, Copy)]
struct Slide<T> {
    from: T,
    to: T,
    started: i64,
}

impl<T> Slide<T> {
    fn new(from: T, to: T) -> Self {
        Self {
            from,
            to,
            started: gtk::glib::monotonic_time(),
        }
    }

    fn progress(&self, now: i64) -> f64 {
        let duration = i64::from(motion::ms(200)) * 1000;
        let elapsed = (now - self.started).clamp(0, duration);
        1.0 - (1.0 - elapsed as f64 / duration as f64).powi(3)
    }
}

type Finish = Box<dyn FnOnce(&Rc<SplitView>)>;

/// A single split group. Its tile widgets survive layout edits.
pub struct SplitView {
    group: GroupId,
    root: gtk::Box,
    scroller: gtk::ScrolledWindow,
    add: gtk::Button,
    extent: gtk::Box,
    canvas: gtk::Fixed,
    line: gtk::Box,
    layout: RefCell<SplitLayout>,
    tiles: RefCell<Vec<Tile>>,
    board: RefCell<Option<(Metrics, Board)>>,
    ui: Weak<EditorWindow>,
    focused: Cell<Option<TabId>>,
    formation: Cell<Option<(TabId, Rect)>>,
    finish: RefCell<Option<Finish>>,
    pending_scroll: Cell<Option<TabId>>,
    scroll_slide: Cell<Option<Slide<(f64, f64)>>>,
    ticking: Cell<bool>,
    drag: RefCell<Option<Drag>>,
    gap: Cell<u32>,
    capture: gtk::EventControllerLegacy,
    logged_pins: RefCell<Vec<bool>>,
}

impl SplitView {
    pub fn new(
        ui: &Rc<EditorWindow>,
        group: GroupId,
        infos: Vec<TileInfo>,
        layout: &SplitLayout,
        formation: Option<(TabId, i32, i32)>,
        gap: u32,
    ) -> Rc<Self> {
        let scale = ui.state().scale();
        let extent = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let canvas = gtk::Fixed::new();
        canvas.add_css_class("gl-split-canvas");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.add_css_class("gl-split-drop-line");
        line.set_can_target(false);
        line.set_visible(false);
        canvas.put(&line, 0.0, 0.0);

        // The scrolling extent comes from the layout, independent of
        // transient positions while a tile is lifted or sliding.
        let plane = gtk::Overlay::new();
        plane.set_child(Some(&extent));
        plane.add_overlay(&canvas);
        plane.set_measure_overlay(&canvas, false);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-split-scroll");
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        let viewport =
            gtk::Viewport::new(Some(&scroller.hadjustment()), Some(&scroller.vadjustment()));
        viewport.set_scroll_to_focus(false);
        viewport.set_child(Some(&plane));
        scroller.set_child(Some(&viewport));

        let root = gtk::Box::new(gtk::Orientation::Horizontal, scaled(GAP_S, scale));
        root.add_css_class("gl-split");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.append(&scroller);

        let add = gtk::Button::new();
        add.set_focus_on_click(false);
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

        let band = tile_bar_height(scale, ui.state().ui_text_size()) + scaled(LINE_THIN, scale);
        let border = scaled(LINE_THIN, scale);
        let view = Rc::new(Self {
            group,
            root,
            scroller,
            add,
            extent,
            canvas,
            line,
            layout: RefCell::new(layout.clone()),
            tiles: RefCell::new(Vec::new()),
            board: RefCell::new(None),
            ui: Rc::downgrade(ui),
            focused: Cell::new(None),
            formation: Cell::new(formation.map(|(id, w, h)| {
                (
                    id,
                    Rect {
                        x: -border,
                        y: -band - border,
                        w: w + 2 * border,
                        h: h + band + 2 * border,
                    },
                )
            })),
            finish: RefCell::new(None),
            pending_scroll: Cell::new(None),
            scroll_slide: Cell::new(None),
            ticking: Cell::new(false),
            drag: RefCell::new(None),
            gap: Cell::new(gap),
            capture: gtk::EventControllerLegacy::new(),
            logged_pins: RefCell::new(Vec::new()),
        });
        let bar = tile_bar_height(scale, ui.state().ui_text_size());
        let old_band = crate::look::tokens::pill_height(scale, ui.state().ui_text_size())
            + scaled(GAP_S, scale);
        crate::log!(
            "split",
            "pane bar {bar} px; pill band removed: +{} px per pane",
            old_band - bar
        );
        view.sync_tiles(infos);
        view.wire();
        #[cfg(debug_assertions)]
        view.install_debug_action();
        view
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Whether the split is still animating a scroll, a tile or waiting to
    /// start one.
    #[cfg(test)]
    pub fn settling(&self) -> bool {
        self.pending_scroll.get().is_some()
            || self.scroll_slide.get().is_some()
            || self
                .tiles
                .borrow()
                .iter()
                .any(|tile| tile.slide.get().is_some())
    }

    pub fn group(&self) -> GroupId {
        self.group
    }

    pub fn sync(self: &Rc<Self>, infos: Vec<TileInfo>, layout: &SplitLayout) {
        if &*self.layout.borrow() == layout {
            return;
        }
        self.clear_drag();
        self.sync_tiles(infos);
        *self.layout.borrow_mut() = layout.clone();
        self.relayout(true);
        if let Some(id) = self.focused.get() {
            self.queue_scroll(id);
        }
    }

    fn sync_tiles(self: &Rc<Self>, infos: Vec<TileInfo>) {
        let mut tiles = self.tiles.borrow_mut();
        tiles.retain(|tile| {
            if infos.iter().any(|info| info.id == tile.id) {
                return true;
            }
            tile.frame.remove(&tile.body);
            self.canvas.remove(&tile.slot);
            false
        });
        for info in infos {
            if !tiles.iter().any(|tile| tile.id == info.id) {
                tiles.push(self.make_tile(&info));
            }
        }
    }

    fn make_tile(self: &Rc<Self>, info: &TileInfo) -> Tile {
        let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        slot.add_css_class("gl-tile-slot");
        slot.set_valign(gtk::Align::Start);

        let bar = gtk::CenterBox::new();
        bar.add_css_class("gl-tile-bar");
        bar.set_tooltip_text(Some(&info.tooltip));
        bar.update_property(&[gtk::accessible::Property::Label(info.title.as_str())]);
        crate::log!("split", "tile bar \"{}\"", info.title);
        let view = TabView {
            title: info.title.clone(),
            active: false,
            modified: info.modified,
            admin: info.admin,
        };
        bar.set_center_widget(Some(&tab_content(&view, 48)));
        let close = gtk::Button::new();
        close.set_focus_on_click(false);
        close.add_css_class("gl-tile-close");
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
        let render = gtk::Button::new();
        render.set_focus_on_click(false);
        render.add_css_class("gl-tile-action");
        render.set_valign(gtk::Align::Center);
        crate::header::show_render_state(&render, info.rendered);
        let weak_ui = self.ui.clone();
        render.connect_clicked(move |_| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.toggle_tile_rendered(id);
            }
        });
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        buttons.append(&render);
        buttons.append(&close);
        bar.set_end_widget(Some(&buttons));

        let click = gtk::GestureClick::new();
        click.set_button(1);
        let weak_ui = self.ui.clone();
        click.connect_released(move |_, _, _, _| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.focus_view(id);
            }
        });
        bar.add_controller(click);

        let middle = gtk::GestureClick::new();
        middle.set_button(2);
        let weak_ui = self.ui.clone();
        middle.connect_released(move |_, _, _, _| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.close_view(id);
            }
        });
        bar.add_controller(middle);

        let right = gtk::GestureClick::new();
        right.set_button(3);
        let weak_ui = self.ui.clone();
        right.connect_pressed(move |gesture, _, x, y| {
            if let Some(ui) = weak_ui.upgrade()
                && let Some(anchor) = gesture.widget()
            {
                ui.tile_menu(id, &anchor, x, y);
            }
        });
        bar.add_controller(right);

        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("gl-tile");
        frame.set_hexpand(true);
        frame.set_vexpand(true);
        let rule = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rule.add_css_class("gl-tile-bar-rule");
        rule.set_can_target(false);
        let body = info.body.clone();
        body.set_hexpand(true);
        body.set_vexpand(true);
        frame.append(&bar);
        frame.append(&rule);
        frame.append(&body);
        slot.append(&frame);
        self.canvas.put(&slot, 0.0, 0.0);
        Tile {
            id,
            title: RefCell::new(info.title.clone()),
            tooltip: RefCell::new(info.tooltip.clone()),
            slot,
            frame,
            bar,
            render,
            body,
            pose: Cell::new(
                self.formation
                    .get()
                    .filter(|(id, _)| *id == info.id)
                    .map(|(_, rect)| Pose::free(rect)),
            ),
            slide: Cell::new(None),
            stuck: Cell::new(false),
        }
    }

    fn wire(self: &Rc<Self>) {
        for adjustment in [self.scroller.hadjustment(), self.scroller.vadjustment()] {
            let weak = Rc::downgrade(self);
            adjustment.connect_notify_local(Some("page-size"), move |_, _| {
                if let Some(view) = weak.upgrade() {
                    view.ensure_tick();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.root.connect_map(move |_| {
            if let Some(view) = weak.upgrade() {
                view.ensure_tick();
            }
        });
        let weak = Rc::downgrade(self);
        self.scroller
            .vadjustment()
            .connect_value_changed(move |adjustment| {
                if let Some(view) = weak.upgrade() {
                    view.paint();
                    crate::log_verbose!(
                        "split",
                        "vertical scroll {:.0}, pinned columns {:?}",
                        adjustment.value(),
                        view.pinned_columns()
                    );
                }
            });
        self.wire_input();
    }

    fn metrics(&self) -> Metrics {
        let (scale, text) = self.ui.upgrade().map_or((1.0, 1.0), |ui| {
            (ui.state().scale(), ui.state().ui_text_size())
        });
        Metrics {
            w: self.scroller.hadjustment().page_size().round() as i32,
            h: self.scroller.vadjustment().page_size().round() as i32,
            scale,
            bar_h: tile_bar_height(scale, text),
            gap: scaled(f64::from(self.gap.get()), scale),
        }
    }

    pub fn update_metrics(self: &Rc<Self>) {
        self.root.set_spacing(scaled(GAP_S, self.metrics().scale));
        self.ensure_tick();
    }

    /// The Pane Gap setting changed. Relayout from the current model, which
    /// keeps hand widths and heights.
    pub fn set_gap(self: &Rc<Self>, gap: u32) {
        if self.gap.replace(gap) == gap {
            return;
        }
        self.clear_drag();
        self.relayout(true);
    }

    /// A dragged bar's tooltip must not linger over the drop. Disable every
    /// tile's tooltip while a drag is active and restore the full text after.
    fn show_tooltips(&self, show: bool) {
        for tile in self.tiles.borrow().iter() {
            tile.bar.set_has_tooltip(show);
            if show {
                tile.bar.set_tooltip_text(Some(&tile.tooltip.borrow()));
            } else {
                tile.bar.set_tooltip_text(None);
            }
        }
    }

    fn relayout(self: &Rc<Self>, animate: bool) {
        let metrics = self.metrics();
        if metrics.w <= 1 || metrics.h <= 1 || self.finish.borrow().is_some() {
            return;
        }
        let layout = self.layout.borrow().clone();
        let board = Board::new(&layout, metrics);
        self.show_layout(&layout, &board, metrics, animate);
        if self.formation.take().is_some() && animate {
            crate::log!("split", "formed a split from the standalone editor");
        }
        *self.board.borrow_mut() = Some((metrics, board));
    }

    fn show_layout(
        self: &Rc<Self>,
        layout: &SplitLayout,
        board: &Board,
        metrics: Metrics,
        animate: bool,
    ) {
        let scroll = self.scroll().1;
        let pins: Vec<_> = (0..board.slots.len())
            .map(|column| board.column_fits(column, metrics))
            .collect();
        let mut moving = 0;
        let tiles = self.tiles.borrow();
        for (column, (ids, slots)) in layout.columns.iter().zip(&board.slots).enumerate() {
            for (&id, &rect) in ids.iter().zip(slots) {
                if self.is_lifted(id) {
                    continue;
                }
                let Some(tile) = tiles.iter().find(|tile| tile.id == id) else {
                    continue;
                };
                moving += usize::from(self.place(
                    tile,
                    Pose {
                        rect,
                        pin: f64::from(pins[column]),
                        stick: 1.0,
                    },
                    animate,
                ));
            }
        }
        self.update_join_classes(layout, metrics, &tiles);
        drop(tiles);
        self.set_extent(board.w, board.h, moving > 0);
        for (column, pinned) in pins.iter().enumerate() {
            if self.logged_pins.borrow().get(column) != Some(pinned) {
                crate::log!(
                    "split",
                    "column {} {}",
                    column + 1,
                    if *pinned {
                        "pinned"
                    } else {
                        "scrolls vertically"
                    }
                );
            }
        }
        *self.logged_pins.borrow_mut() = pins;
        self.paint();
        crate::log!(
            "split",
            "{} columns {:?}, widths {:?}, heights {:?}, gap {} px, body {}x{} of {}x{}, scroll y={scroll}",
            layout.columns.len(),
            layout.columns.iter().map(Vec::len).collect::<Vec<_>>(),
            board
                .slots
                .iter()
                .filter_map(|rows| rows.first().map(|rect| rect.w))
                .collect::<Vec<_>>(),
            board
                .slots
                .iter()
                .map(|rows| rows.iter().map(|rect| rect.h).collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            metrics.gap(),
            board.w,
            board.h,
            metrics.w,
            metrics.h,
        );
        self.log_motion(moving, animate);
        self.ensure_tick();
    }

    /// At a 0 px gap the pane borders touch. Mark the shared edges so CSS can
    /// drop the trailing border and square the corner, leaving one line.
    fn update_join_classes(&self, layout: &SplitLayout, metrics: Metrics, tiles: &[Tile]) {
        let joined = metrics.gap() == 0;
        for (column, ids) in layout.columns.iter().enumerate() {
            for (row, id) in ids.iter().enumerate() {
                let Some(tile) = tiles.iter().find(|tile| tile.id == *id) else {
                    continue;
                };
                for class in ["join-left", "join-right", "join-top", "join-bottom"] {
                    tile.frame.remove_css_class(class);
                }
                if !joined {
                    continue;
                }
                if column > 0 {
                    tile.frame.add_css_class("join-left");
                }
                if column + 1 < layout.columns.len() {
                    tile.frame.add_css_class("join-right");
                }
                if row > 0 {
                    tile.frame.add_css_class("join-top");
                }
                if row + 1 < ids.len() {
                    tile.frame.add_css_class("join-bottom");
                }
            }
        }
    }

    fn pinned_columns(&self) -> Vec<usize> {
        self.logged_pins
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(column, pinned)| pinned.then_some(column + 1))
            .collect()
    }

    fn motion_enabled(&self) -> bool {
        self.root.is_mapped() && self.root.settings().is_gtk_enable_animations()
    }

    fn place(&self, tile: &Tile, end: Pose, animate: bool) -> bool {
        if animate && self.motion_enabled() {
            if tile.slide.get().is_some_and(|slide| slide.to == end) {
                return false;
            }
            let start = tile.pose.get().unwrap_or_else(|| {
                let metrics = self.metrics();
                Pose {
                    rect: Rect {
                        h: metrics.minimum_pixels(),
                        ..end.rect
                    },
                    ..end
                }
            });
            if start != end {
                tile.pose.set(Some(start));
                tile.slide.set(Some(Slide::new(start, end)));
                return true;
            }
        }
        tile.pose.set(Some(end));
        tile.slide.set(None);
        false
    }

    fn log_motion(&self, count: usize, requested: bool) {
        if requested && self.motion_enabled() {
            crate::log!(
                "split",
                "animate {} ms: {count} tiles move",
                motion::ms(200)
            );
        } else {
            crate::log!("split", "layout applied directly");
        }
    }

    fn set_extent(&self, w: i32, h: i32, keep_old: bool) {
        let w = if keep_old {
            w.max(self.extent.width_request())
        } else {
            w
        };
        let h = if keep_old {
            h.max(self.extent.height_request())
        } else {
            h
        };
        self.extent.set_size_request(w, h);
    }

    fn paint(&self) {
        let metrics = self.metrics();
        let scroll = self.scroll().1.round() as i32;
        for tile in self.tiles.borrow().iter() {
            let Some(pose) = tile.pose.get() else {
                continue;
            };
            let rect = pose.drawn(scroll, metrics);
            self.canvas
                .move_(&tile.slot, f64::from(rect.x), f64::from(rect.y));
            tile.slot.set_size_request(rect.w, rect.h);
            let stuck = pose.stick > 0.0
                && scroll > pose.rect.y + blend(0, scroll, pose.pin)
                && rect.y == scroll;
            if tile.stuck.replace(stuck) != stuck {
                if stuck {
                    crate::log!(
                        "split",
                        "pane {} stuck (frame {} px)",
                        tile.title.borrow(),
                        rect.h
                    );
                } else {
                    crate::log!("split", "pane {} unstuck", tile.title.borrow());
                }
            }
        }
    }

    fn ensure_tick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        self.root.add_tick_callback(move |_, _| {
            if let Some(view) = weak.upgrade() {
                if view.tick() {
                    return gtk::glib::ControlFlow::Continue;
                }
                view.ticking.set(false);
            }
            gtk::glib::ControlFlow::Break
        });
    }

    fn tick(self: &Rc<Self>) -> bool {
        let dissolving = self.finish.borrow().is_some();
        let metrics = self.metrics();
        if !dissolving
            && self.drag.borrow().is_none()
            && self
                .board
                .borrow()
                .as_ref()
                .is_none_or(|(old, _)| *old != metrics)
        {
            self.relayout(true);
        }
        let now = gtk::glib::monotonic_time();
        let mut moving = false;
        for tile in self.tiles.borrow().iter() {
            if let Some(slide) = tile.slide.get() {
                let progress = slide.progress(now);
                tile.pose.set(Some(slide.from.mix(slide.to, progress)));
                if progress == 1.0 {
                    tile.slide.set(None);
                } else {
                    moving = true;
                }
            }
        }
        if let Some(slide) = self.scroll_slide.get() {
            let progress = slide.progress(now);
            self.set_scroll((
                interpolate(slide.from.0, slide.to.0, progress),
                interpolate(slide.from.1, slide.to.1, progress),
            ));
            if progress == 1.0 {
                self.scroll_slide.set(None);
            }
        }
        self.paint();
        if dissolving && !moving && self.scroll_slide.get().is_none() {
            let finish = self.finish.borrow_mut().take();
            if let Some(finish) = finish {
                finish(self);
                crate::log!("split", "dissolved into the standalone editor");
            }
            return false;
        }
        if !moving
            && self.drag.borrow().is_none()
            && let Some((_, board)) = &*self.board.borrow()
        {
            self.set_extent(board.w, board.h, false);
        }
        self.start_pending_scroll();
        let dragging = self.tick_edge_scroll(now);
        moving
            || dragging
            || self.pending_scroll.get().is_some()
            || self.scroll_slide.get().is_some()
    }

    fn scroll(&self) -> (f64, f64) {
        (
            self.scroller.hadjustment().value(),
            self.scroller.vadjustment().value(),
        )
    }

    fn set_scroll(&self, (x, y): (f64, f64)) {
        self.scroller.hadjustment().set_value(x);
        self.scroller.vadjustment().set_value(y);
    }

    pub fn set_focused(self: &Rc<Self>, id: TabId) {
        if self.focused.get() == Some(id) || !self.tiles.borrow().iter().any(|tile| tile.id == id) {
            return;
        }
        self.focused.set(Some(id));
        for tile in self.tiles.borrow().iter() {
            let active = tile.id == id;
            if active {
                crate::log!("split", "focused {}", tile.title.borrow());
                tile.frame.add_css_class("focused");
                tile.slot.add_css_class("focused");
            } else {
                tile.frame.remove_css_class("focused");
                tile.slot.remove_css_class("focused");
            }
        }
        self.queue_scroll(id);
    }

    /// A load or a rename changed one or more tabs' names. Update the tile
    /// bars in place; the header strip refreshes itself separately.
    pub fn refresh_titles(&self, titles: &[(TabId, String, bool, bool, String)]) {
        for tile in self.tiles.borrow().iter() {
            let Some((_, title, modified, admin, tooltip)) =
                titles.iter().find(|(id, _, _, _, _)| *id == tile.id)
            else {
                continue;
            };
            *tile.title.borrow_mut() = title.clone();
            *tile.tooltip.borrow_mut() = tooltip.clone();
            tile.bar.set_tooltip_text(Some(tooltip));
            tile.bar
                .update_property(&[gtk::accessible::Property::Label(title.as_str())]);
            tile.bar.set_center_widget(Some(&tab_content(
                &crate::window::TabView {
                    title: title.clone(),
                    active: true,
                    modified: *modified,
                    admin: *admin,
                },
                48,
            )));
            crate::log!("split", "tile bar \"{title}\"");
        }
    }

    /// Show, hide or flip one tile's Markdown toggle.
    pub fn set_render_state(&self, id: TabId, state: Option<bool>) {
        if let Some(tile) = self.tiles.borrow().iter().find(|tile| tile.id == id) {
            crate::header::show_render_state(&tile.render, state);
        }
    }

    fn queue_scroll(self: &Rc<Self>, id: TabId) {
        self.pending_scroll.set(Some(id));
        self.ensure_tick();
    }

    fn start_pending_scroll(&self) {
        let Some(id) = self.pending_scroll.get() else {
            return;
        };
        let board = self.board.borrow();
        let Some((metrics, board)) = &*board else {
            return;
        };
        let horizontal = self.scroller.hadjustment();
        let vertical = self.scroller.vadjustment();
        if horizontal.upper() < f64::from(board.w) || vertical.upper() < f64::from(board.h) {
            return;
        }
        self.pending_scroll.set(None);
        let layout = self.layout.borrow();
        let Some((column, row)) = layout.columns.iter().enumerate().find_map(|(column, ids)| {
            ids.iter()
                .position(|candidate| *candidate == id)
                .map(|row| (column, row))
        }) else {
            return;
        };
        let rect = board.slots[column][row];
        let start = self.scroll();
        let x = reveal(start.0, metrics.w, rect.x, rect.right())
            .clamp(0.0, f64::from(board.w - metrics.w));
        let y = if board.column_fits(column, *metrics) {
            start.1
        } else {
            reveal(start.1, metrics.h, rect.y, rect.bottom())
        }
        .clamp(0.0, f64::from(board.h - metrics.h));
        if self.animate_scroll_to((x, y)) {
            crate::log!(
                "split",
                "animate {} ms: scroll to tile {id}, x={x:.0} y={y:.0}, Add Column strip {} px",
                motion::ms(200),
                self.add.width()
            );
        }
    }

    fn animate_scroll_to(&self, end: (f64, f64)) -> bool {
        self.scroll_slide.set(None);
        let start = self.scroll();
        if start == end {
            return false;
        }
        if self.motion_enabled() {
            self.scroll_slide.set(Some(Slide::new(start, end)));
            true
        } else {
            self.set_scroll(end);
            false
        }
    }

    /// Morph the remaining editor into the allocation of a normal tab.
    pub fn dissolve(self: &Rc<Self>, keep: TabId, done: impl FnOnce(&Rc<Self>) + 'static) -> bool {
        if !self.motion_enabled() {
            return false;
        }
        self.clear_drag();
        self.pending_scroll.set(None);
        let metrics = self.metrics();
        let border = scaled(LINE_THIN, metrics.scale);
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles
            .iter()
            .find(|tile| tile.id == keep && tile.pose.get().is_some())
        else {
            return false;
        };
        let end = Rect {
            x: -border,
            y: -border,
            w: self.root.width() + 2 * border,
            h: self.root.height() + 2 * border,
        };
        for other in tiles.iter().filter(|other| other.id != keep) {
            other.slot.set_visible(false);
            other.slide.set(None);
        }
        tile.frame.remove_css_class("focused");
        self.add.set_visible(false);
        self.root.set_can_target(false);
        self.place(tile, Pose::free(end), true);
        self.animate_scroll_to((0.0, 0.0));
        *self.finish.borrow_mut() = Some(Box::new(done));
        crate::log!(
            "split",
            "animate {} ms: dissolve split into tile {keep}",
            motion::ms(200)
        );
        self.ensure_tick();
        true
    }

    /// Return editors to the window before changing the displayed group.
    pub fn release(&self) {
        self.clear_drag();
        if let Some(ui) = self.ui.upgrade() {
            ui.gtk_window().remove_controller(&self.capture);
        }
        for tile in self.tiles.borrow_mut().drain(..) {
            tile.frame.remove(&tile.body);
        }
    }
}

fn reveal(value: f64, page: i32, start: i32, end: i32) -> f64 {
    if f64::from(start) < value || end - start > page {
        f64::from(start)
    } else {
        value.max(f64::from(end - page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::tokens::{LINE_THIN, TILE_MIN_W, scaled, tile_bar_height};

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
        // M2c3 raised this to 20 s; a busy `check.sh` still timed out once, so
        // M2d raises the ceiling again. The condition is unchanged.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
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
        let fixed = canvas.last_child().expect("split tile layer");
        let tile = std::iter::successors(fixed.first_child(), gtk::Widget::next_sibling)
            .find(|widget| widget.has_css_class("focused"))
            .expect("focused tile");
        wait_for(|| !ui.split_settling());
        let scale = ui.state().scale();
        let gap = scaled(f64::from(ui.state().split_gap()), scale);
        let minimum = scaled(TILE_MIN_W, scale);
        let min_content = 2 * gap + count as i32 * minimum + (count as i32 - 1) * gap;
        wait_for(|| horizontal.upper() >= f64::from(min_content));
        assert!(horizontal.page_size() < f64::from(2 * minimum));
        wait_for(|| {
            let bounds = tile.compute_bounds(&canvas).expect("allocated tile bounds");
            let start = f64::from(bounds.x());
            let end = start + f64::from(bounds.width());
            let value = horizontal.value();
            let column_start = gap + column_index as i32 * (minimum + gap);
            start == f64::from(column_start)
                && start >= value
                && end <= value + horizontal.page_size()
        });
    }

    fn assert_pinned_and_stuck(ui: &EditorWindow) {
        let scroller = split_scroller(ui.gtk_window().upcast_ref()).expect("split scroller");
        let viewport = scroller
            .child()
            .and_downcast::<gtk::Viewport>()
            .expect("viewport");
        let canvas = viewport
            .child()
            .and_then(|plane| plane.last_child())
            .expect("tile layer");
        let mut tiles = std::iter::successors(canvas.first_child(), gtk::Widget::next_sibling)
            .filter(|child| child.has_css_class("gl-tile-slot"));
        let tall = tiles.next().expect("first tile");
        let pinned = tiles.nth(2).expect("first tile in the second column");
        let vertical = scroller.vadjustment();
        wait_for(|| !ui.split_settling());
        wait_for(|| vertical.upper() > vertical.page_size() + 100.0);
        let top = |tile: &gtk::Widget| tile.compute_bounds(&viewport).expect("visible tile").y();
        let before = tall.height();
        vertical.set_value(100.0);
        wait_for(|| top(&tall).abs() < 1.0 && top(&pinned).abs() < 1.0 && tall.height() < before);
        assert_eq!(tall.height(), before - 100);
        let frame = tall.first_child().expect("tile frame");
        let bar = frame.first_child().expect("tile bar");
        let rule = bar.next_sibling().expect("bar rule");
        let bar = bar.compute_bounds(&tall).expect("bar allocation");
        let rule = rule.compute_bounds(&tall).expect("rule allocation");
        let scale = ui.state().scale();
        let border = scaled(LINE_THIN, scale) as f32;
        assert_eq!(
            bar.y(),
            border,
            "the stuck bar sits inside the pane's top edge"
        );
        assert_eq!(
            bar.height(),
            tile_bar_height(scale, ui.state().ui_text_size()) as f32
        );
        assert_eq!(rule.y(), bar.y() + bar.height());
        assert_eq!(rule.height(), scaled(LINE_THIN, scale) as f32);
        vertical.set_value(0.0);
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
        assert_pinned_and_stuck(&ui);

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

    #[gtk::test]
    fn next_focus_walks_three_columns_and_wraps() {
        let application = adw::Application::builder()
            .application_id("io.github.kcanady21.GimbalText.TestM4aReading")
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
        state.dispatch(Caller::Ui, Invocation::new("split.add-column"));
        let columns = ui.split_columns();
        assert_eq!(
            columns.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![2, 2, 1],
            "three uneven columns"
        );
        let order: Vec<_> = columns.iter().flatten().copied().collect();
        let start = ui.focused_tab_id().expect("a focused tile");
        let start_index = order.iter().position(|id| *id == start).unwrap();
        for step in 1..=order.len() {
            state.dispatch(Caller::Ui, Invocation::new("split.focus-next"));
            let expected = order[(start_index + step) % order.len()];
            assert_eq!(ui.focused_tab_id(), Some(expected), "step {step}");
        }
        assert_eq!(ui.focused_tab_id(), Some(start), "next wraps to the start");
        state.dispatch(Caller::Ui, Invocation::new("split.focus-previous"));
        assert_eq!(
            ui.focused_tab_id(),
            Some(order[(start_index + order.len() - 1) % order.len()]),
            "previous wraps backwards"
        );
        ui.gtk_window().destroy();
    }
}
