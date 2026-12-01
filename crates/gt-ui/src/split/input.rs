// SPDX-License-Identifier: GPL-3.0-or-later
// From gimbal-files 7a56702: crates/fm-ui/src/split.rs
//! Gesture handling and drag previews.

use std::rc::Rc;

use gt_core::workspace::{
    Drop, Heights, SplitLayout, TabId, Width, apply_drop, heights_after_change, push_size,
    widths_after_change,
};
use gtk::{gdk, glib, prelude::*};

#[cfg(debug_assertions)]
use gtk::gio;

use crate::look::tokens::{SPLIT_SCROLL_EDGE, TILE_MIN_W, scaled};

use super::geometry::{Board, Border, Rect, border_at, drop_at, drop_line};
use super::{Pose, SplitView};

#[derive(Clone)]
pub(super) struct Drag {
    start: (f64, f64),
    start_scroll: (f64, f64),
    active: bool,
    kind: DragKind,
}

#[derive(Clone)]
enum DragKind {
    Tile {
        id: TabId,
        grab: (i32, i32),
        rect: Rect,
        pointer: (f64, f64),
        target: Option<Drop>,
        last_tick: i64,
    },
    Border {
        border: Border,
        preview: SplitLayout,
    },
}

impl SplitView {
    pub(super) fn wire_input(self: &Rc<Self>) {
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |gesture, x, y| {
            if let Some(view) = weak.upgrade() {
                if let Some(candidate) = view.drag_at(x, y) {
                    *view.drag.borrow_mut() = Some(candidate);
                } else {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |gesture, dx, dy| {
            if let Some(view) = weak.upgrade() {
                view.drag_update(gesture, dx, dy);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |gesture, dx, dy| {
            if let Some(view) = weak.upgrade() {
                let released = gesture.current_event().is_some_and(|event| {
                    matches!(
                        event.event_type(),
                        gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd
                    )
                });
                if released {
                    view.drag_end(dx, dy);
                } else {
                    view.cancel_drag();
                }
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_cancel(move |_, _| {
            if let Some(view) = weak.upgrade() {
                view.cancel_drag();
            }
        });
        self.scroller.add_controller(drag);

        let reset = gtk::GestureClick::new();
        reset.set_button(1);
        reset.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        reset.connect_pressed(move |gesture, n, x, y| {
            let Some(view) = weak.upgrade() else { return };
            if n == 2
                && let Some(border) = view.hover_border(x, y)
            {
                view.clear_drag();
                gesture.set_state(gtk::EventSequenceState::Claimed);
                view.reset_border(border);
            }
        });
        self.scroller.add_controller(reset);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(view) = weak.upgrade() {
                view.set_resize_cursor(view.hover_border(x, y));
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(view) = weak.upgrade() {
                view.set_resize_cursor(None);
            }
        });
        self.scroller.add_controller(motion);

        self.capture
            .set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        self.capture.connect_event(move |_, event| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let stop = match event.event_type() {
                gdk::EventType::ButtonPress => {
                    event
                        .downcast_ref::<gdk::ButtonEvent>()
                        .is_some_and(|press| press.button() != 1)
                        && view.cancel_drag()
                }
                gdk::EventType::KeyPress => {
                    event
                        .downcast_ref::<gdk::KeyEvent>()
                        .is_some_and(|press| press.keyval() == gdk::Key::Escape)
                        && view.cancel_drag()
                }
                gdk::EventType::GrabBroken => {
                    view.cancel_drag();
                    false
                }
                _ => false,
            };
            if stop {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        if let Some(ui) = self.ui.upgrade() {
            ui.gtk_window().add_controller(self.capture.clone());
        }

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |_, _, _| {
            if let Some(view) = weak.upgrade() {
                view.stop_scroll();
            }
            glib::Propagation::Proceed
        });
        self.scroller.add_controller(wheel);
    }

    fn stop_scroll(&self) {
        self.pending_scroll.set(None);
        self.scroll_slide.set(None);
    }

    fn drag_at(&self, x: f64, y: f64) -> Option<Drag> {
        if self.finish.borrow().is_some() {
            return None;
        }
        let point = self.content_point(x, y);
        let kind = if let Some(id) = self.bar_at(x, y) {
            let tiles = self.tiles.borrow();
            let tile = tiles.iter().find(|tile| tile.id == id)?;
            let pose = tile.pose.get()?;
            let rect = pose.drawn(self.scroll().1.round() as i32, self.metrics());
            DragKind::Tile {
                id,
                rect,
                grab: (point.0 - rect.x, point.1 - rect.y),
                pointer: (x, y),
                target: None,
                last_tick: 0,
            }
        } else {
            DragKind::Border {
                border: self.hover_border(x, y)?,
                preview: self.layout.borrow().clone(),
            }
        };
        Some(Drag {
            start: (x, y),
            start_scroll: self.scroll(),
            active: false,
            kind,
        })
    }

    fn content_point(&self, x: f64, y: f64) -> (i32, i32) {
        let (sx, sy) = self.scroll();
        ((x + sx).round() as i32, (y + sy).round() as i32)
    }

    fn picked(&self, x: f64, y: f64) -> Option<gtk::Widget> {
        let (x, y) = self.content_point(x, y);
        self.canvas
            .pick(f64::from(x), f64::from(y), gtk::PickFlags::DEFAULT)
    }

    fn bar_at(&self, x: f64, y: f64) -> Option<TabId> {
        let mut widget = self.picked(x, y);
        let tiles = self.tiles.borrow();
        while let Some(picked) = widget {
            if picked.has_css_class("gl-pill-close") {
                return None;
            }
            if picked.has_css_class("gl-tile-bar") {
                return tiles
                    .iter()
                    .find(|tile| picked == tile.bar)
                    .map(|tile| tile.id);
            }
            widget = picked.parent();
        }
        None
    }

    fn hover_border(&self, x: f64, y: f64) -> Option<Border> {
        let zero_gap = self
            .board
            .borrow()
            .as_ref()
            .is_some_and(|(metrics, _)| metrics.gap() == 0);
        let mut widget = self.picked(x, y);
        while let Some(picked) = widget {
            // At a 0 px gap the shared border is inside both frames, so the
            // pick lands on a pane. `border_at` still limits the hit to its
            // narrow grab band.
            if picked.has_css_class("gl-tile-bar") || (picked.has_css_class("gl-tile") && !zero_gap)
            {
                return None;
            }
            widget = picked.parent();
        }
        let grid = self.board.borrow();
        let (metrics, board) = grid.as_ref()?;
        let (x, y) = self.content_point(x, y);
        let scroll = self.scroll().1.round() as i32;
        border_at(
            &board.offset_slots(*metrics, scroll),
            x,
            y,
            *metrics,
            scroll,
        )
    }

    fn set_resize_cursor(&self, border: Option<Border>) {
        let name = match border {
            Some(Border::Width(_)) => Some("col-resize"),
            Some(Border::Height { .. }) => Some("row-resize"),
            None => None,
        };
        self.scroller.set_cursor_from_name(name);
    }

    pub(super) fn is_lifted(&self, id: TabId) -> bool {
        self.drag.borrow().as_ref().is_some_and(|drag| {
            drag.active && matches!(drag.kind, DragKind::Tile { id: from, .. } if id == from)
        })
    }

    fn drag_update(self: &Rc<Self>, gesture: &gtk::GestureDrag, dx: f64, dy: f64) {
        let Some(mut drag) = self.drag.borrow().clone() else {
            return;
        };
        if !drag.active {
            let (x, y) = drag.start;
            let start_x = x.round() as i32;
            let start_y = y.round() as i32;
            if !self.scroller.drag_check_threshold(
                start_x,
                start_y,
                (x + dx).round() as i32,
                (y + dy).round() as i32,
            ) {
                return;
            }
            drag.active = true;
            self.stop_scroll();
            self.show_tooltips(false);
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let DragKind::Tile { id, .. } = drag.kind
                && let Some(tile) = self.tiles.borrow().iter().find(|tile| tile.id == id)
            {
                tile.slot.insert_before(&self.canvas, gtk::Widget::NONE);
            }
            *self.drag.borrow_mut() = Some(drag.clone());
        }
        self.update_preview(drag, dx, dy);
    }

    fn update_preview(self: &Rc<Self>, mut drag: Drag, dx: f64, dy: f64) {
        match &mut drag.kind {
            DragKind::Tile { pointer, .. } => {
                *pointer = (drag.start.0 + dx, drag.start.1 + dy);
                *self.drag.borrow_mut() = Some(drag);
                self.preview_tile();
                self.ensure_tick();
            }
            DragKind::Border { border, preview } => {
                let metrics = self.metrics();
                let delta = match border {
                    Border::Width(_) => metrics.design(dx.round() as i32),
                    Border::Height { .. } => metrics.design(dy.round() as i32),
                };
                if let Some(next) = self.pushed_layout(*border, delta)
                    && next != *preview
                {
                    *preview = next.clone();
                    *self.drag.borrow_mut() = Some(drag);
                    self.show_layout(&next, &Board::new(&next, metrics), metrics, false);
                }
            }
        }
    }

    fn pushed_layout(&self, border: Border, delta: i32) -> Option<SplitLayout> {
        let mut next = self.layout.borrow().clone();
        if delta == 0 {
            return Some(next);
        }
        let grid = self.board.borrow();
        let (metrics, base) = grid.as_ref()?;
        match border {
            Border::Width(column) => {
                if column + 1 >= next.columns.len() {
                    return None;
                }
                for (index, (width, rows)) in next.widths.iter_mut().zip(&base.slots).enumerate() {
                    let current = match width {
                        Width::Hand(px) => *px,
                        Width::Default => metrics.design(rows.first()?.w),
                    };
                    let change = if index == column { delta } else { 0 };
                    *width = Width::Hand(push_size(current, change, TILE_MIN_W as i32));
                }
            }
            Border::Height { column, row } => {
                let stored = next.heights.get(column)?;
                let mut heights: Vec<_> = Board::base_heights(&next, *metrics, column)
                    .iter()
                    .map(|height| metrics.design(*height))
                    .collect();
                if let Heights::Hand(hand) = stored {
                    for (remembered, height) in hand.iter().zip(&mut heights) {
                        *height = *remembered;
                    }
                }
                if row >= heights.len() {
                    return None;
                }
                let height = heights.get_mut(row.checked_sub(1)?)?;
                *height = push_size(*height, delta, metrics.minimum_height());
                next.heights[column] = Heights::Hand(heights);
            }
        }
        Some(next)
    }

    fn preview_tile(self: &Rc<Self>) {
        let Some(Drag {
            kind:
                DragKind::Tile {
                    id,
                    grab,
                    rect,
                    pointer,
                    target,
                    ..
                },
            ..
        }) = self.drag.borrow().clone()
        else {
            return;
        };
        let metrics = self.metrics();
        let scroll = self.scroll().1.round() as i32;
        let (x, y) = self.content_point(pointer.0, pointer.1);
        let layout = self.layout.borrow().clone();

        let grid = self.board.borrow();
        let Some((_, board)) = &*grid else { return };
        let slots = board.offset_slots(metrics, scroll);
        let accepted = (pointer.0 >= 0.0
            && pointer.0 < f64::from(metrics.w)
            && pointer.1 >= 0.0
            && pointer.1 < f64::from(metrics.h))
        .then(|| drop_at(&layout.columns, &slots, id, x, y))
        .flatten()
        .and_then(|drop| apply_drop(&layout.columns, id, drop).map(|next| (drop, next)));
        let next_target = accepted.as_ref().map(|(drop, _)| *drop);
        let line =
            next_target.and_then(|drop| drop_line(&layout.columns, &slots, drop, metrics, scroll));
        drop(grid);

        if target != next_target {
            if let Some(Drag {
                kind: DragKind::Tile { target, .. },
                ..
            }) = self.drag.borrow_mut().as_mut()
            {
                *target = next_target;
            }
            let preview = accepted.map_or_else(
                || layout.clone(),
                |(_, columns)| SplitLayout {
                    heights: heights_after_change(&layout.columns, &layout.heights, &columns),
                    widths: widths_after_change(layout.widths.len(), &layout.widths, &columns),
                    columns,
                },
            );
            let preview_board = Board::new(&preview, metrics);
            self.show_layout(&preview, &preview_board, metrics, true);
        }
        if let Some(tile) = self.tiles.borrow().iter().find(|tile| tile.id == id) {
            self.place(
                tile,
                Pose::free(Rect {
                    x: x - grab.0,
                    y: y - grab.1,
                    ..rect
                }),
                false,
            );
        }
        self.line.set_visible(line.is_some());
        if let Some(line) = line {
            self.canvas
                .move_(&self.line, f64::from(line.x), f64::from(line.y));
            self.line.set_size_request(line.w, line.h);
            self.line.insert_before(&self.canvas, gtk::Widget::NONE);
        }
        self.paint();
    }

    pub(super) fn tick_edge_scroll(self: &Rc<Self>, now: i64) -> bool {
        let mut drag = self.drag.borrow_mut();
        let Some(Drag {
            active: true,
            kind: DragKind::Tile {
                pointer, last_tick, ..
            },
            ..
        }) = drag.as_mut()
        else {
            return false;
        };
        let elapsed = if *last_tick == 0 {
            0
        } else {
            (now - *last_tick).clamp(0, 50_000)
        };
        *last_tick = now;
        let (px, py) = *pointer;
        drop(drag);
        let grid = self.board.borrow();
        let Some((metrics, board)) = &*grid else {
            return true;
        };
        let (x, y) = self.scroll();
        let edge = f64::from(scaled(SPLIT_SCROLL_EDGE, metrics.scale));
        let progress = elapsed as f64 / 1_000_000.0;
        let end = (
            edge_scroll(px, x, metrics.w, board.w, edge, progress),
            edge_scroll(py, y, metrics.h, board.h, edge, progress),
        );
        drop(grid);
        if end != (x, y) {
            self.set_scroll(end);
            self.preview_tile();
        }
        true
    }

    fn drag_end(self: &Rc<Self>, dx: f64, dy: f64) {
        let drag = self.drag.borrow().clone();
        let Some(drag) = drag.filter(|drag| drag.active) else {
            self.clear_drag();
            return;
        };
        let start = drag.start_scroll;
        self.update_preview(drag, dx, dy);
        let drag = self.drag.borrow_mut().take();
        self.line.set_visible(false);
        self.show_tooltips(true);
        match drag.map(|drag| drag.kind) {
            Some(DragKind::Tile {
                id,
                target: Some(drop),
                ..
            }) => {
                if !self.finish_drop(id, drop) {
                    self.animate_scroll_to(start);
                }
            }
            Some(DragKind::Border { preview, .. }) => self.commit_sizes(preview),
            _ => {
                self.relayout(true);
                self.animate_scroll_to(start);
                crate::log!("split", "release without a drop; sliding tiles back");
            }
        }
    }

    fn finish_drop(self: &Rc<Self>, from: TabId, drop: Drop) -> bool {
        let accepted = self
            .ui
            .upgrade()
            .is_some_and(|ui| ui.split_drop(self.group, from, drop));
        if !accepted {
            self.relayout(true);
        }
        crate::log!(
            "split",
            "tile {from} {} drop {drop:?}",
            if accepted { "accepted" } else { "refused" }
        );
        accepted
    }

    pub(super) fn clear_drag(&self) {
        self.drag.borrow_mut().take();
        self.line.set_visible(false);
        self.show_tooltips(true);
    }

    fn cancel_drag(self: &Rc<Self>) -> bool {
        let drag = self.drag.borrow_mut().take();
        self.line.set_visible(false);
        self.show_tooltips(true);
        if let Some(drag) = drag.filter(|drag| drag.active) {
            self.relayout(true);
            self.animate_scroll_to(drag.start_scroll);
            crate::log!("split", "drag cancelled; sliding tiles back");
            return true;
        }
        false
    }

    fn reset_border(self: &Rc<Self>, border: Border) {
        let mut next = self.layout.borrow().clone();
        match border {
            Border::Width(column) if column + 1 < next.widths.len() => {
                next.widths.fill(Width::Default)
            }
            Border::Height { column, .. } if column < next.heights.len() => {
                next.heights[column] = Heights::Default
            }
            _ => return,
        }
        self.commit_sizes(next);
        crate::log!("split", "reset {border:?} to default");
    }

    fn commit_sizes(self: &Rc<Self>, layout: SplitLayout) {
        if let Some(ui) = self.ui.upgrade() {
            ui.split_sizes(self.group, layout);
        }
        self.ensure_tick();
    }

    #[cfg(debug_assertions)]
    pub(super) fn install_debug_action(self: &Rc<Self>) {
        use gtk::glib::variant::StaticVariantType;

        if std::env::var_os("GIMBAL_TEXT_TEST_SPLIT").is_none() {
            return;
        }
        let Some(app) = self
            .ui
            .upgrade()
            .and_then(|ui| ui.gtk_window().application())
        else {
            return;
        };
        let action = gio::SimpleAction::new("split-test", Some(&String::static_variant_type()));
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, arg| {
            if let Some(view) = weak.upgrade()
                && let Some(arg) = arg.and_then(glib::Variant::str)
                && view.root.is_mapped()
            {
                view.debug_action(arg);
            }
        });
        app.add_action(&action);
    }

    #[cfg(debug_assertions)]
    fn debug_action(self: &Rc<Self>, arg: &str) {
        let parts: Vec<_> = arg.split(':').collect();
        let number = |value: &str| value.parse::<usize>().ok();
        let index = |value: &str| number(value)?.checked_sub(1);
        let tile = |value: &str| {
            self.layout
                .borrow()
                .columns
                .iter()
                .flatten()
                .nth(index(value)?)
                .copied()
        };
        let command = match parts.as_slice() {
            ["drop", from, "swap", target] => tile(from).zip(tile(target).map(Drop::Swap)),
            ["drop", from, "insert", column, row] => tile(from).zip(
                index(column)
                    .zip(index(row))
                    .map(|(column, row)| Drop::Insert { column, row }),
            ),
            ["drop", from, "new", at] => tile(from).zip(index(at).map(|at| Drop::NewColumn { at })),
            ["gap", value] => {
                if let Ok(gap) = value.parse::<u32>()
                    && let Some(ui) = self.ui.upgrade()
                {
                    ui.state().set_split_gap(gap);
                    crate::log!("split", "debug pane gap {gap} px");
                }
                return;
            }
            ["scroll", x, y] => {
                if let Ok(x) = x.parse()
                    && let Ok(y) = y.parse()
                {
                    self.stop_scroll();
                    self.set_scroll((x, y));
                    crate::log!(
                        "split",
                        "debug scrolled to {:?}, pinned columns {:?}",
                        self.scroll(),
                        self.pinned_columns()
                    );
                }
                return;
            }
            ["width", column, delta] => {
                if let Some(column) = index(column)
                    && let Ok(delta) = delta.parse()
                    && let Some(next) = self.pushed_layout(Border::Width(column), delta)
                {
                    self.commit_sizes(next);
                }
                return;
            }
            ["height", column, row, delta] => {
                if let Some(column) = index(column)
                    && let Some(row) = number(row)
                    && let Ok(delta) = delta.parse()
                    && let Some(next) = self.pushed_layout(Border::Height { column, row }, delta)
                {
                    self.commit_sizes(next);
                }
                return;
            }
            ["reset-width"] => {
                self.reset_border(Border::Width(0));
                return;
            }
            ["reset-height", column] => {
                if let Some(column) = index(column) {
                    self.reset_border(Border::Height { column, row: 1 });
                }
                return;
            }
            _ => None,
        };
        if let Some((from, drop)) = command {
            self.finish_drop(from, drop);
        } else {
            crate::log!("split", "invalid debug action {arg:?}");
        }
    }
}

fn edge_scroll(
    pointer: f64,
    current: f64,
    page: i32,
    content: i32,
    edge: f64,
    elapsed: f64,
) -> f64 {
    let page = f64::from(page);
    let edge = edge.min(page / 2.0);
    if !(0.0..page).contains(&pointer) || edge <= 0.0 {
        return current;
    }
    let leading = (1.0 - pointer / edge).max(0.0);
    let trailing = (1.0 - (page - pointer) / edge).max(0.0);
    let distance = (trailing - leading) * edge * 18.0 * elapsed;
    (current + distance).clamp(0.0, (f64::from(content) - page).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_scrolling_works_in_both_directions_and_stops_at_the_extent() {
        assert!(edge_scroll(10.0, 100.0, 500, 800, 48.0, 0.02) < 100.0);
        assert!(edge_scroll(490.0, 100.0, 500, 800, 48.0, 0.02) > 100.0);
        assert_eq!(edge_scroll(270.0, 100.0, 500, 800, 48.0, 0.02), 100.0);
        assert_eq!(edge_scroll(490.0, 300.0, 500, 800, 48.0, 0.02), 300.0);
        assert_eq!(edge_scroll(10.0, 0.0, 500, 800, 48.0, 0.02), 0.0);
    }
}
