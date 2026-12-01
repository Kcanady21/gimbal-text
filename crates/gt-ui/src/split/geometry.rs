// SPDX-License-Identifier: GPL-3.0-or-later
// From gimbal-files 7a56702: crates/fm-ui/src/split.rs
//! Split geometry in scrolled content coordinates.

use gt_core::workspace::{Drop, Heights, SplitLayout, TabId, Width};

use crate::look::tokens::{GAP_S, LINE_THIN, TILE_MIN_FRAME_H, TILE_MIN_W, scaled};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Metrics {
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    /// The pane's title bar, from the same text and scale arithmetic as CSS.
    pub bar_h: i32,
    /// The gap between panes and the split's left, right and bottom margin,
    /// in scrolled pixels.
    pub gap: i32,
}

impl Metrics {
    fn margin(self) -> i32 {
        self.gap
    }

    fn inner_h(self) -> i32 {
        (self.h - self.margin()).max(1)
    }

    pub fn gap(self) -> i32 {
        self.gap
    }

    fn min_frame(self) -> i32 {
        scaled(TILE_MIN_FRAME_H, self.scale)
    }

    pub fn design(self, pixels: i32) -> i32 {
        (f64::from(pixels) / self.scale).round() as i32
    }

    pub fn minimum_pixels(self) -> i32 {
        self.bar_h + scaled(LINE_THIN, self.scale) + self.min_frame()
    }

    pub fn minimum_height(self) -> i32 {
        ((f64::from(self.minimum_pixels())) / self.scale).ceil() as i32
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Board {
    pub slots: Vec<Vec<Rect>>,
    pub w: i32,
    pub h: i32,
}

impl Board {
    pub fn new(layout: &SplitLayout, metrics: Metrics) -> Self {
        let Metrics { w, h, scale, .. } = metrics;
        let inset = metrics.margin();
        let gap = metrics.gap();
        let minimum = scaled(TILE_MIN_W, scale);
        let count = layout.columns.len();
        let mut widths: Vec<_> = (0..count)
            .map(|column| match layout.widths.get(column) {
                Some(Width::Hand(width)) => Some(scaled(f64::from(*width), scale).max(minimum)),
                _ => None,
            })
            .collect();
        let defaults = widths.iter().filter(|width| width.is_none()).count() as i32;
        let available = w
            - 2 * inset
            - count.saturating_sub(1) as i32 * gap
            - widths.iter().flatten().sum::<i32>();
        if defaults > 0 {
            let available = available.max(defaults * minimum);
            let each = available / defaults;
            let mut remainder = available % defaults;
            for width in widths.iter_mut().rev().filter(|width| width.is_none()) {
                let extra = i32::from(remainder > 0);
                *width = Some(each + extra);
                remainder -= extra;
            }
        }

        let mut x = inset;
        let mut bottom = 0;
        let slots = layout
            .columns
            .iter()
            .zip(widths)
            .enumerate()
            .map(|(column, (ids, width))| {
                let width = width.unwrap_or(minimum);
                let mut y = 0;
                let heights = Self::base_heights(layout, metrics, column);
                let used = heights.iter().sum::<i32>() + ids.len().saturating_sub(1) as i32 * gap;
                let fill = (metrics.inner_h() - used).max(0);
                let slots = heights
                    .into_iter()
                    .enumerate()
                    .map(|(row, height)| {
                        let height = height + if row + 1 == ids.len() { fill } else { 0 };
                        let rect = Rect {
                            x,
                            y,
                            w: width,
                            h: height,
                        };
                        bottom = bottom.max(rect.bottom());
                        y += height + gap;
                        rect
                    })
                    .collect();
                x += width + gap;
                slots
            })
            .collect();
        Self {
            slots,
            w: x.max(w),
            h: (bottom + inset).max(h),
        }
    }

    /// Pixel heights before the last-tile fill. Retain existing design values
    /// when starting a later drag, even at a fractional interface scale.
    pub fn base_heights(layout: &SplitLayout, metrics: Metrics, column: usize) -> Vec<i32> {
        let n = layout.columns[column].len();
        if n == 0 {
            return Vec::new();
        }
        let inner = metrics.inner_h();
        let minimum = metrics.minimum_pixels();
        let share = (inner - (n - 1) as i32 * metrics.gap()) / n as i32;
        let half_floor = if n > 2 { inner / 2 } else { 0 };
        let default = share.max(half_floor).max(minimum);
        let hand = match layout.heights.get(column) {
            Some(Heights::Hand(heights)) => heights.as_slice(),
            _ => &[],
        };
        (0..n)
            .map(|row| {
                hand.get(row)
                    .map(|height| scaled(f64::from(*height), metrics.scale).max(minimum))
                    .unwrap_or(default)
            })
            .collect()
    }

    pub fn column_fits(&self, column: usize, metrics: Metrics) -> bool {
        self.slots[column]
            .last()
            .is_none_or(|last| last.bottom() <= metrics.inner_h())
    }

    /// Pinned columns move by the adjustment in content coordinates, so
    /// they stay still after GTK translates the viewport.
    pub fn offset_slots(&self, metrics: Metrics, scroll: i32) -> Vec<Vec<Rect>> {
        self.slots
            .iter()
            .enumerate()
            .map(|(column, slots)| {
                let offset = if self.column_fits(column, metrics) {
                    scroll
                } else {
                    0
                };
                slots
                    .iter()
                    .map(|slot| Rect {
                        y: slot.y + offset,
                        ..*slot
                    })
                    .collect()
            })
            .collect()
    }
}

/// The whole pane is one frame now, so the title bar sticks with its top edge
/// and the frame's bottom keeps moving until only the minimum pane is left.
pub(super) fn stuck_geometry(slot: Rect, scroll: i32, metrics: Metrics) -> Rect {
    if slot.y >= scroll {
        return slot;
    }
    let min_slot = metrics.minimum_height().min(slot.h);
    let y = scroll.min(slot.bottom() - min_slot);
    Rect {
        y,
        h: slot.bottom() - y,
        ..slot
    }
}

fn column_edges(slots: &[Rect]) -> Option<(i32, i32, i32, i32)> {
    let first = slots.first()?;
    Some((first.x, first.right(), first.y, slots.last()?.bottom()))
}

pub(super) fn drop_at(
    columns: &[Vec<TabId>],
    slots: &[Vec<Rect>],
    from: TabId,
    x: i32,
    y: i32,
) -> Option<Drop> {
    let mut previous = None;
    for (column, rows) in slots.iter().enumerate() {
        let Some((left, right, _, _)) = column_edges(rows) else {
            continue;
        };
        if previous.is_some_and(|edge| x >= edge && x < left) {
            return Some(Drop::NewColumn { at: column });
        }
        previous = Some(right);
        if x < left || x >= right {
            continue;
        }
        for (index, pair) in rows.windows(2).enumerate() {
            let [above, below] = [pair[0], pair[1]];
            if y >= above.bottom() - (above.h / 5).max(1) && y < below.y + (below.h / 5).max(1) {
                return Some(Drop::Insert {
                    column,
                    row: index + 1,
                });
            }
        }
        let last = *rows.last()?;
        if y >= last.bottom() - (last.h / 5).max(1) {
            return Some(Drop::Insert {
                column,
                row: rows.len(),
            });
        }
        return rows.iter().zip(&columns[column]).find_map(|(rect, id)| {
            (*id != from && rect.contains(x, y)).then_some(Drop::Swap(*id))
        });
    }
    previous
        .filter(|edge| x >= *edge)
        .map(|_| Drop::NewColumn { at: columns.len() })
}

pub(super) fn drop_line(
    columns: &[Vec<TabId>],
    slots: &[Vec<Rect>],
    drop: Drop,
    metrics: Metrics,
    scroll: i32,
) -> Option<Rect> {
    let thin = scaled(LINE_THIN, metrics.scale);
    match drop {
        Drop::NewColumn { at } => {
            let left = slots.get(at.checked_sub(1)?)?.last()?.right();
            let right = slots
                .get(at)
                .and_then(|rows| rows.first())
                .map_or(left, |rect| rect.x);
            Some(Rect {
                x: (left + right - thin) / 2,
                y: scroll,
                w: thin,
                h: metrics.inner_h(),
            })
        }
        Drop::Insert { column, row } => {
            let rows = slots.get(column)?;
            let above = rows.get(row.checked_sub(1)?)?;
            let gap = rows
                .get(row)
                .map_or(metrics.gap(), |below| below.y - above.bottom());
            Some(Rect {
                x: above.x,
                y: above.bottom() + gap / 2 - thin / 2,
                w: above.w,
                h: thin,
            })
        }
        Drop::Swap(target) => {
            let rect = columns.iter().zip(slots).find_map(|(ids, rows)| {
                ids.iter()
                    .position(|id| *id == target)
                    .and_then(|row| rows.get(row))
            })?;
            let drawn = stuck_geometry(*rect, scroll, metrics);
            Some(Rect {
                x: drawn.x,
                y: drawn.y,
                w: drawn.w,
                h: thin,
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Border {
    Width(usize),
    Height { column: usize, row: usize },
}

/// The full strip between frames. At a 0 px gap there is no strip, so a
/// `gap-s` grab band centred on the shared edge keeps borders draggable.
pub(super) fn border_at(
    slots: &[Vec<Rect>],
    x: i32,
    y: i32,
    metrics: Metrics,
    scroll: i32,
) -> Option<Border> {
    let grab = scaled(GAP_S, metrics.scale);
    for (column, rows) in slots.iter().enumerate() {
        let Some((left, right, top, bottom)) = column_edges(rows) else {
            continue;
        };
        if let Some((next, _, next_top, next_bottom)) =
            slots.get(column + 1).and_then(|rows| column_edges(rows))
        {
            let in_gutter = if metrics.gap() == 0 {
                x >= right - grab / 2 && x < right + grab / 2
            } else {
                x >= right && x < next
            };
            if in_gutter && y >= top.min(next_top) && y < bottom.max(next_bottom) {
                return Some(Border::Width(column));
            }
        }
        if x >= left && x < right {
            for (index, pair) in rows.windows(2).enumerate() {
                let edge = pair[0].bottom();
                let next_top = stuck_geometry(pair[1], scroll, metrics).y;
                let hit = if metrics.gap() == 0 {
                    y >= edge - grab / 2 && y < edge + grab / 2
                } else {
                    y >= edge && y < next_top
                };
                if hit {
                    return Some(Border::Height {
                        column,
                        row: index + 1,
                    });
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(counts: &[usize]) -> SplitLayout {
        let mut ids = (1..).map(TabId::from_raw);
        SplitLayout {
            columns: counts
                .iter()
                .map(|n| ids.by_ref().take(*n).collect())
                .collect(),
            heights: vec![Heights::Default; counts.len()],
            widths: vec![Width::Default; counts.len()],
        }
    }

    fn metrics(w: i32, h: i32) -> Metrics {
        metrics_gap(w, h, 16)
    }

    fn metrics_gap(w: i32, h: i32, gap: i32) -> Metrics {
        Metrics {
            w,
            h,
            scale: 1.0,
            bar_h: crate::look::tokens::tile_bar_height(1.0, 1.0),
            gap,
        }
    }

    #[test]
    fn default_columns_share_if_they_fit_and_scroll_at_the_width_floor() {
        let layout = layout(&[1, 1, 1]);
        let wide = Board::new(&layout, metrics(2000, 1000));
        assert_eq!(wide.w, 2000);
        assert_eq!(wide.slots[2][0].right(), 1984);
        let narrow = Board::new(&layout, metrics(1200, 800));
        assert_eq!(narrow.w, 1792);
        assert!(narrow.slots.iter().all(|column| column[0].w == 576));
    }

    #[test]
    fn hand_width_survives_view_resize_and_scale() {
        let mut layout = layout(&[1, 1, 1]);
        layout.widths = vec![Width::Hand(612), Width::Hand(700), Width::Hand(820)];
        let board = Board::new(
            &layout,
            Metrics {
                scale: 2.0,
                ..metrics_gap(5000, 1200, 32)
            },
        );
        assert_eq!(
            board
                .slots
                .iter()
                .map(|column| column[0].w)
                .collect::<Vec<_>>(),
            [1224, 1400, 1640]
        );
        assert_eq!(board.slots[0][0].x, 32);
        assert_eq!(board.slots[1][0].x - board.slots[0][0].right(), 32);
    }

    #[test]
    fn last_tile_fills_and_default_tall_columns_keep_the_half_floor() {
        let view = metrics(2000, 1000);
        let mut layout = layout(&[3, 2, 1]);
        layout.heights[1] = Heights::Hand(vec![122, 122]);
        let board = Board::new(&layout, view);
        assert_eq!(board.slots[0][0].h, 492);
        assert_eq!(board.slots[1][0].h, 122);
        assert_eq!(board.slots[1][1].h, 846);
        assert_eq!(board.slots[2][0].h, 984);
        let smaller = Board::new(&layout, metrics(2000, 700));
        assert_eq!(smaller.slots[1][0].h, 122);
        assert_eq!(smaller.slots[1][1].h, 546);
    }

    #[test]
    fn pinned_columns_and_two_tall_columns_use_the_same_scroll() {
        let view = metrics(3000, 700);
        let board = Board::new(&layout(&[3, 1, 4, 2]), view);
        let scrolled = board.offset_slots(view, 250);
        assert_eq!(
            scrolled.iter().map(|rows| rows[0].y).collect::<Vec<_>>(),
            [0, 250, 0, 250]
        );
        for column in [1, 3] {
            assert_eq!(
                scrolled[column].last().unwrap().bottom(),
                board.slots[column].last().unwrap().bottom() + 250
            );
        }
    }

    #[test]
    fn the_gap_is_the_column_spacing_and_the_outer_margin() {
        for gap in [0, 16, 48] {
            let mut layout = layout(&[1, 1, 1]);
            layout.widths = vec![Width::Hand(300); 3];
            let view = metrics_gap(2000, 1000, gap);
            let board = Board::new(&layout, view);
            assert_eq!(board.slots[0][0].x, gap, "left margin at {gap}");
            for column in 1..3 {
                assert_eq!(
                    board.slots[column][0].x - board.slots[column - 1][0].right(),
                    gap,
                    "column gap at {gap}"
                );
            }
            assert_eq!(board.slots[0][0].h, 1000 - gap, "bottom margin at {gap}");
            assert_eq!(board.w, 2000, "no side scrolling at {gap}");
        }
    }

    #[test]
    fn a_stuck_bar_keeps_its_top_and_bottom_until_the_minimum_scrolls_off() {
        let view = metrics(1000, 700);
        let slot = Rect {
            x: 45,
            y: 20,
            w: 580,
            h: 360,
        };
        assert_eq!(stuck_geometry(slot, 20, view), slot);
        let stuck = stuck_geometry(slot, 150, view);
        assert_eq!(stuck.y, 150);
        assert_eq!(stuck.bottom(), slot.bottom());
        let at_floor = stuck_geometry(slot, 400, view);
        assert_eq!(at_floor.h, view.minimum_pixels());
        assert_eq!(at_floor.bottom(), slot.bottom());
        assert!(at_floor.y < 400);
    }

    #[test]
    fn swap_insert_and_new_column_hit_bands_use_the_visible_column_positions() {
        let view = metrics(2400, 700);
        let layout = layout(&[2, 2, 1]);
        let board = Board::new(&layout, view);
        let slots = board.offset_slots(view, 110);
        let from = layout.columns[0][0];
        let hit = |x, y| drop_at(&layout.columns, &slots, from, x, y);
        let [first, second] = [slots[0][0], slots[0][1]];
        let inside = first.x + 10;
        assert_eq!(hit(inside, first.y + 20), None);
        assert_eq!(hit(inside, first.bottom() - first.h / 5 - 1), None);
        for y in [
            first.bottom() - first.h / 5,
            first.bottom(),
            second.y,
            second.y + second.h / 5 - 1,
        ] {
            assert_eq!(hit(inside, y), Some(Drop::Insert { column: 0, row: 1 }));
        }
        assert_eq!(
            hit(inside, second.y + second.h / 5),
            Some(Drop::Swap(layout.columns[0][1]))
        );
        assert_eq!(
            hit(inside, second.bottom() + 30),
            Some(Drop::Insert { column: 0, row: 2 })
        );
        let target = slots[1][0];
        assert_eq!(
            hit(target.x + 1, target.y + 20),
            Some(Drop::Swap(layout.columns[1][0]))
        );
        for at in 1..=3 {
            let x = slots[at - 1][0].right();
            let drop = Drop::NewColumn { at };
            assert_eq!(hit(x, 200), Some(drop));
            let line = drop_line(&layout.columns, &slots, drop, view, 110).unwrap();
            assert_eq!(line.y, 110);
            assert_eq!(line.w, 2);
        }
        assert_eq!(hit(first.x - 1, 200), None);
    }

    #[test]
    fn a_border_grabs_from_one_frame_bottom_to_the_next_frame_top() {
        let view = metrics(2000, 700);
        let board = Board::new(&layout(&[2, 2, 1]), view);
        let rows = &board.slots[0];
        let x = rows[0].x + 20;
        for y in [rows[0].bottom(), rows[0].bottom() + 1, rows[1].y - 1] {
            assert_eq!(
                border_at(&board.slots, x, y, view, 0),
                Some(Border::Height { column: 0, row: 1 })
            );
        }
        assert_eq!(border_at(&board.slots, x, rows[1].y, view, 0), None);
        assert_eq!(
            border_at(&board.slots, rows[0].right(), 330, view, 0),
            Some(Border::Width(0))
        );
    }

    #[test]
    fn a_zero_gap_keeps_a_gap_s_wide_band_around_the_shared_line() {
        let view = metrics_gap(2000, 700, 0);
        let board = Board::new(&layout(&[2, 2]), view);
        let first = board.slots[0][0];
        let shared_x = first.right();
        let shared_y = first.bottom();
        for x in [shared_x - 3, shared_x, shared_x + 3] {
            assert_eq!(
                border_at(&board.slots, x, 100, view, 0),
                Some(Border::Width(0)),
                "width grab at {x}"
            );
        }
        assert_eq!(border_at(&board.slots, shared_x - 5, 100, view, 0), None);
        for y in [shared_y - 3, shared_y, shared_y + 3] {
            assert_eq!(
                border_at(&board.slots, 20, y, view, 0),
                Some(Border::Height { column: 0, row: 1 }),
                "height grab at {y}"
            );
        }
        assert_eq!(border_at(&board.slots, 20, shared_y - 5, view, 0), None);
    }
}
