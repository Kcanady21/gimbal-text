// SPDX-License-Identifier: GPL-3.0-or-later
// From gimbal-files 7a56702: crates/fm-core/src/workspace/mod.rs
//! The workspace model: the pills, the groups and the split layout.
//!
//! Ported from gimbal-files 7a56702 `crates/fm-core/src/workspace/mod.rs`,
//! with Gimbal Text's views as [`TabId`]s and no folder history. A [`Window`]
//! holds its strip of pills in order, each naming a [`Group`]; a group holds
//! one or more tab ids and, when it has two or more, the split view's columns
//! and remembered heights and widths. Nothing here draws anything or knows
//! about documents: the split rules are pure functions in [`self::split`].

mod split;

#[cfg(test)]
mod tests;

pub use split::{
    AddColumn, Columns, Drop, FocusDir, Heights, Selection, Width, add_column, add_column_plan,
    add_to_shorter, apply_drop, column_counts, columns_after_insert, columns_after_new_column,
    columns_after_swap, columns_without, heights_after_change, initial_columns, move_to_column,
    move_within_column, neighbour, push_size, reading_order, selection_after, widths_after_change,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

macro_rules! stable_id {
    ($name:ident) => {
        /// A stable id from the window's one counter. Numbers are never reused,
        /// so a closed entity's id never names a new one.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Build an id from a stored number. The live model takes ids from
            /// its counter instead.
            pub const fn from_raw(raw: u64) -> Self {
                Self(raw)
            }

            pub const fn raw(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

stable_id!(GroupId);
stable_id!(TabId);

/// The split view's data for one group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitLayout {
    /// The columns, left first, each top to bottom.
    pub columns: Columns,
    /// Each column's remembered heights.
    pub heights: Vec<Heights>,
    /// Each column's width.
    pub widths: Vec<Width>,
}

impl SplitLayout {
    fn single(tab: TabId) -> Self {
        Self {
            columns: vec![vec![tab]],
            heights: vec![Heights::Default],
            widths: vec![Width::Default],
        }
    }

    fn columns_only(columns: Columns) -> Self {
        let count = columns.len();
        Self {
            columns,
            heights: vec![Heights::Default; count],
            widths: vec![Width::Default; count],
        }
    }
}

/// One group of tabs, shown as a normal pill with one tab and as the split
/// view with two or more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    /// The group's tabs in column order (left column top to bottom, then the
    /// next). The layout's column lists hold exactly these ids.
    pub tabs: Vec<TabId>,
    pub layout: SplitLayout,
    /// A user-chosen name, if any.
    pub name: Option<String>,
    /// The number in the default "Group N" label. Only a split shows it.
    pub number: u32,
}

impl Group {
    fn new(id: GroupId, number: u32, tabs: Vec<TabId>) -> Self {
        let columns = initial_columns(&tabs);
        let mut group = Self {
            id,
            tabs,
            layout: SplitLayout::columns_only(columns),
            name: None,
            number,
        };
        reorder_tabs(&mut group);
        group
    }

    /// Whether this group shows as the split view.
    pub fn is_split(&self) -> bool {
        self.tabs.len() >= 2
    }

    /// The default label "Group N", or the chosen name.
    pub fn title(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("Group {}", self.number))
    }

    pub fn first_tab(&self) -> Option<TabId> {
        self.tabs.first().copied()
    }

    pub fn tab(&self, id: TabId) -> Option<TabId> {
        self.tabs.iter().copied().find(|candidate| *candidate == id)
    }
}

/// One window: its strip, its groups, its focused tab and its pill selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The header's pills in strip order; each names a group.
    pub pills: Vec<GroupId>,
    pub groups: BTreeMap<GroupId, Group>,
    /// The focused tab. It always belongs to one of this window's groups.
    pub focused_tab: TabId,
    /// The pill selection: one flag per pill, and the Shift anchor (a pill
    /// index).
    pub selection: Selection,
    next_group: u64,
}

/// What a close removed, so the caller can tear down the views.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    /// The tab that was removed.
    pub tab: TabId,
    /// The group it belonged to.
    pub group: GroupId,
    /// True when the group itself is gone.
    pub group_closed: bool,
}

/// What a group close removes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedGroup {
    pub group: GroupId,
    pub tabs: Vec<TabId>,
}

/// One group read back from a session file. `columns` name positions in
/// `tabs`; the constructor turns them into [`TabId`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredGroup {
    pub name: Option<String>,
    pub number: u32,
    pub tabs: Vec<TabId>,
    pub columns: Vec<Vec<usize>>,
    pub heights: Vec<Heights>,
    pub widths: Vec<Width>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    NoSuchTab(TabId),
    NoSuchGroup(GroupId),
    PillOutOfRange { index: usize, len: usize },
    NotEnoughTabs { selected: usize },
    AlreadyInGroup,
    EmptyGroupName,
    LastInGroup,
    LastGroup,
    DropRefused,
    GroupNotSplit,
    EmptyWindow,
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorkspaceError::NoSuchTab(tab) => write!(f, "no tab {tab}"),
            WorkspaceError::NoSuchGroup(group) => write!(f, "no group {group}"),
            WorkspaceError::PillOutOfRange { index, len } => {
                write!(f, "pill {index} is outside 0..{len}")
            }
            WorkspaceError::NotEnoughTabs { selected } => {
                write!(f, "a split needs two tabs, not {selected}")
            }
            WorkspaceError::AlreadyInGroup => f.write_str("the tab is already in that group"),
            WorkspaceError::EmptyGroupName => f.write_str("a group name cannot be empty"),
            WorkspaceError::LastInGroup => f.write_str("the tab is its group's last"),
            WorkspaceError::LastGroup => f.write_str("the group is the window's last"),
            WorkspaceError::DropRefused => f.write_str("the drop would empty a column"),
            WorkspaceError::GroupNotSplit => f.write_str("the group is not a split"),
            WorkspaceError::EmptyWindow => f.write_str("the window has no tabs"),
        }
    }
}

impl std::error::Error for WorkspaceError {}

impl Window {
    /// A window with one single-tab group.
    pub fn new(first_tab: TabId) -> Self {
        let id = GroupId::from_raw(1);
        let group = Group::new(id, 1, vec![first_tab]);
        Self {
            pills: vec![id],
            groups: BTreeMap::from([(id, group)]),
            focused_tab: first_tab,
            selection: Selection::new(1),
            next_group: 1,
        }
    }

    /// Rebuild a window from a session's groups, in strip order. The session's
    /// positional columns become the ids the caller made for each view. Of two
    /// splits with the same number, the second gets a free one.
    pub fn restored(groups: Vec<RestoredGroup>, focused_tab: TabId) -> Result<Self, String> {
        if groups.is_empty() {
            return Err("the session window has no groups".to_string());
        }
        let mut built = Vec::with_capacity(groups.len());
        let mut seen_tabs = BTreeSet::new();
        for (index, spec) in groups.into_iter().enumerate() {
            if spec.tabs.is_empty() {
                return Err(format!("group {} has no tabs", index + 1));
            }
            let mut flat = Vec::new();
            let mut seen = BTreeSet::new();
            for column in &spec.columns {
                if column.is_empty() {
                    return Err(format!("group {} has an empty column", index + 1));
                }
                for position in column {
                    if *position >= spec.tabs.len() {
                        return Err(format!(
                            "group {} names tab {position} but has {}",
                            index + 1,
                            spec.tabs.len()
                        ));
                    }
                    if !seen.insert(*position) {
                        return Err(format!("group {} names tab {position} twice", index + 1));
                    }
                    flat.push(spec.tabs[*position]);
                }
            }
            if flat.len() != spec.tabs.len() {
                return Err(format!(
                    "group {}'s columns do not hold all its tabs",
                    index + 1
                ));
            }
            for tab in &flat {
                if !seen_tabs.insert(*tab) {
                    return Err(format!("tab {tab} appears in two groups"));
                }
            }
            let split = flat.len() >= 2;
            if split && spec.columns.len() < 2 {
                return Err(format!("split group {} has one column", index + 1));
            }
            let count = spec.columns.len();
            let mut heights = spec.heights;
            heights.resize(count, Heights::Default);
            heights.truncate(count);
            for (column, height) in spec.columns.iter().zip(&mut heights) {
                if let Heights::Hand(values) = height
                    && values.len() != column.len()
                {
                    *height = Heights::Default;
                }
            }
            let mut widths = spec.widths;
            widths.resize(count, Width::Default);
            widths.truncate(count);
            let columns: Columns = spec
                .columns
                .iter()
                .map(|column| column.iter().map(|at| spec.tabs[*at]).collect())
                .collect();
            let id = GroupId::from_raw(index as u64 + 1);
            let group = Group {
                id,
                tabs: flat,
                layout: SplitLayout {
                    columns,
                    heights,
                    widths,
                },
                name: spec.name,
                number: spec.number,
            };
            built.push(group);
        }
        let pills: Vec<GroupId> = built.iter().map(|group| group.id).collect();
        let groups: BTreeMap<GroupId, Group> =
            built.into_iter().map(|group| (group.id, group)).collect();
        if !groups
            .values()
            .any(|group| group.tab(focused_tab).is_some())
        {
            return Err(format!(
                "the focused tab {focused_tab} is outside the window"
            ));
        }
        let mut window = Self {
            pills: pills.clone(),
            groups,
            focused_tab,
            selection: Selection::new(pills.len()),
            next_group: pills.len() as u64,
        };
        // Up to 0.1.4 two splits could have the same number, and were saved so.
        let mut numbers = BTreeSet::new();
        for id in pills {
            let group = &window.groups[&id];
            if group.is_split() && !numbers.insert(group.number) {
                window.became_split(id);
            }
        }
        window.check_invariants()?;
        Ok(window)
    }

    fn take_group_id(&mut self) -> GroupId {
        self.next_group += 1;
        GroupId::from_raw(self.next_group)
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.get(&id)
    }

    pub fn pill_index(&self, id: GroupId) -> Option<usize> {
        self.pills.iter().position(|pill| *pill == id)
    }

    pub fn group_of(&self, tab: TabId) -> Option<&Group> {
        self.groups.values().find(|group| group.tabs.contains(&tab))
    }

    pub fn focused_group(&self) -> Option<&Group> {
        self.group_of(self.focused_tab)
    }

    pub fn focused_pill_index(&self) -> Option<usize> {
        self.focused_group()
            .and_then(|group| self.pill_index(group.id))
    }

    /// Every tab id in display order: pills left to right, each group's
    /// columns left to right, top to bottom.
    pub fn order(&self) -> Vec<TabId> {
        self.pills
            .iter()
            .filter_map(|pill| self.groups.get(pill))
            .flat_map(|group| group.tabs.iter().copied())
            .collect()
    }

    pub fn tab_count(&self) -> usize {
        self.groups.values().map(|group| group.tabs.len()).sum()
    }

    /// A plain click on a pill: focus its first tab, clear the selection and
    /// move the Shift anchor.
    pub fn pill_click(&mut self, index: usize) -> Result<(), WorkspaceError> {
        let group = self.pill_group(index)?;
        let first = self.groups[&group]
            .first_tab()
            .ok_or(WorkspaceError::EmptyWindow)?;
        self.focused_tab = first;
        self.selection.selected.fill(false);
        self.selection.anchor = index;
        Ok(())
    }

    /// A Ctrl-click on a pill: toggle it without moving the Shift anchor.
    pub fn pill_ctrl_click(&mut self, index: usize) -> Result<(), WorkspaceError> {
        let group = self.pill_group(index)?;
        let first = self.groups[&group]
            .first_tab()
            .ok_or(WorkspaceError::EmptyWindow)?;
        self.selection.selected[index] = !self.selection.selected[index];
        self.focused_tab = first;
        Ok(())
    }

    /// A Shift-click on a pill: select from the anchor to it.
    pub fn pill_shift_click(&mut self, index: usize) -> Result<(), WorkspaceError> {
        let group = self.pill_group(index)?;
        let first = self.groups[&group]
            .first_tab()
            .ok_or(WorkspaceError::EmptyWindow)?;
        self.selection = selection_after(&self.selection, index, false, true);
        self.focused_tab = first;
        Ok(())
    }

    fn pill_group(&self, index: usize) -> Result<GroupId, WorkspaceError> {
        self.pills
            .get(index)
            .copied()
            .ok_or(WorkspaceError::PillOutOfRange {
                index,
                len: self.pills.len(),
            })
    }

    /// Focus a tab, used when a tile's own pill is clicked or a file opens
    /// into it.
    pub fn focus_tab(&mut self, tab: TabId) -> Result<(), WorkspaceError> {
        if self.group_of(tab).is_none() {
            return Err(WorkspaceError::NoSuchTab(tab));
        }
        self.focused_tab = tab;
        Ok(())
    }

    /// Move the pill at `from` to strip position `to`.
    pub fn pill_move(&mut self, from: usize, to: usize) -> Result<(), WorkspaceError> {
        let len = self.pills.len();
        if from >= len || to >= len {
            return Err(WorkspaceError::PillOutOfRange {
                index: from.max(to),
                len,
            });
        }
        if from == to {
            return Ok(());
        }
        let group = self.pills.remove(from);
        self.pills.insert(to, group);
        let selected = self.selection.selected.remove(from);
        self.selection.selected.insert(to, selected);
        self.selection.anchor = to;
        Ok(())
    }

    /// Make one split group from the selected pills, at the first selected
    /// pill's position.
    pub fn group_split(&mut self) -> Result<GroupId, WorkspaceError> {
        let selected: Vec<usize> = self
            .selection
            .selected
            .iter()
            .enumerate()
            .filter_map(|(index, value)| value.then_some(index))
            .collect();
        let total: usize = selected
            .iter()
            .map(|index| {
                self.pills
                    .get(*index)
                    .and_then(|group| self.groups.get(group))
                    .map_or(0, |group| group.tabs.len())
            })
            .sum();
        if total < 2 {
            return Err(WorkspaceError::NotEnoughTabs { selected: total });
        }

        let first = selected[0];
        let mut tabs = Vec::new();
        let mut old = Vec::new();
        for index in &selected {
            let group_id = self.pills[*index];
            if let Some(group) = self.groups.get(&group_id) {
                tabs.extend(group.tabs.iter().copied());
                old.push(group_id);
            }
        }

        for index in selected.iter().rev() {
            let group_id = self.pills.remove(*index);
            self.groups.remove(&group_id);
            self.selection.selected.remove(*index);
        }

        let id = self.take_group_id();
        let number = self.free_group_number();
        let group = Group::new(id, number, tabs);
        let first_tab = group
            .first_tab()
            .ok_or(WorkspaceError::NotEnoughTabs { selected: total })?;
        self.pills.insert(first, id);
        self.groups.insert(id, group);
        self.selection = Selection::new(self.pills.len());
        self.selection.anchor = first;
        self.focused_tab = first_tab;
        Ok(id)
    }

    /// Rename the focused group.
    pub fn group_rename(&mut self, name: &str) -> Result<(), WorkspaceError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(WorkspaceError::EmptyGroupName);
        }
        let id = self.focused_group().ok_or(WorkspaceError::EmptyWindow)?.id;
        if let Some(group) = self.groups.get_mut(&id) {
            group.name = Some(name.to_string());
        }
        Ok(())
    }

    /// Add the focused tab to the pill at `target_index`. A single-tab target
    /// and the tab form a split; a split target takes the tab in its shortest
    /// column.
    pub fn group_add_tab(&mut self, target_index: usize) -> Result<(), WorkspaceError> {
        let target = self.pill_group(target_index)?;
        let tab = self.focused_tab;
        let source = self.group_of(tab).ok_or(WorkspaceError::NoSuchTab(tab))?.id;
        if source == target {
            return Err(WorkspaceError::AlreadyInGroup);
        }

        let source_len = self.groups[&source].tabs.len();
        if source_len == 1 {
            if let Some(position) = self.pill_index(source) {
                self.pills.remove(position);
                self.selection.selected.remove(position);
            }
            self.groups.remove(&source);
        } else {
            let group = self.groups.get_mut(&source).expect("the source exists");
            group.tabs.retain(|id| *id != tab);
            let old = group.layout.columns.clone();
            let new = columns_without(&old, tab);
            group.layout.heights = split::heights_after_close(&old, &group.layout.heights, &new);
            group.layout.widths =
                widths_after_change(group.layout.widths.len(), &group.layout.widths, &new);
            group.layout.columns = new;
            reorder_tabs(group);
            normalize(&mut self.groups, source);
        }

        let target_was_split = self.groups[&target].is_split();
        {
            let group = self.groups.get_mut(&target).expect("the target exists");
            let old = group.layout.columns.clone();
            if group.tabs.len() == 1 {
                group.tabs.push(tab);
                group.layout = SplitLayout::columns_only(split::initial_columns(&group.tabs));
            } else {
                split::add_to_shorter(&mut group.layout.columns, tab);
                group.tabs.push(tab);
                group.layout.heights =
                    heights_after_change(&old, &group.layout.heights, &group.layout.columns);
                reorder_tabs(group);
            }
        }
        if !target_was_split {
            self.became_split(target);
        }
        self.focused_tab = tab;
        self.selection = Selection::new(self.pills.len());
        if let Some(position) = self.pill_index(target) {
            self.selection.anchor = position;
        }
        Ok(())
    }

    /// Remove one tab from a group whose other tabs stay. Closing a group's
    /// last tab is [`Self::group_close`]'s job.
    pub fn tab_close(&mut self, tab: TabId) -> Result<Closed, WorkspaceError> {
        let group_id = self.group_of(tab).ok_or(WorkspaceError::NoSuchTab(tab))?.id;
        if self.groups[&group_id].tabs.len() == 1 {
            return Err(WorkspaceError::LastInGroup);
        }

        let old_order = self.order();
        let removed_at = old_order.iter().position(|id| *id == tab).unwrap_or(0);
        let group = self.groups.get_mut(&group_id).expect("the group exists");
        group.tabs.retain(|id| *id != tab);
        let old = group.layout.columns.clone();
        let new = columns_without(&old, tab);
        group.layout.heights = split::heights_after_close(&old, &group.layout.heights, &new);
        group.layout.widths =
            widths_after_change(group.layout.widths.len(), &group.layout.widths, &new);
        group.layout.columns = new;
        reorder_tabs(group);
        normalize(&mut self.groups, group_id);

        let next = old_order
            .get(removed_at + 1)
            .copied()
            .or_else(|| {
                removed_at
                    .checked_sub(1)
                    .and_then(|index| old_order.get(index).copied())
            })
            .filter(|id| *id != tab)
            .or_else(|| self.groups[&group_id].first_tab())
            .ok_or(WorkspaceError::EmptyWindow)?;
        self.focused_tab = next;
        self.selection.selected.fill(false);
        Ok(Closed {
            tab,
            group: group_id,
            group_closed: false,
        })
    }

    /// Close every tab in the focused group.
    pub fn group_close(&mut self) -> Result<ClosedGroup, WorkspaceError> {
        let group_id = self.focused_group().ok_or(WorkspaceError::EmptyWindow)?.id;
        let index = self
            .pill_index(group_id)
            .ok_or(WorkspaceError::NoSuchGroup(group_id))?;
        if self.pills.len() == 1 {
            return Err(WorkspaceError::LastGroup);
        }
        let group = self
            .groups
            .remove(&group_id)
            .ok_or(WorkspaceError::NoSuchGroup(group_id))?;
        self.pills.remove(index);
        self.selection.selected.remove(index);
        let target = index.min(self.pills.len() - 1);
        let next_group = self.pills[target];
        let next = self.groups[&next_group]
            .first_tab()
            .ok_or(WorkspaceError::EmptyWindow)?;
        self.focused_tab = next;
        self.selection.selected.fill(false);
        self.selection.anchor = target;
        Ok(ClosedGroup {
            group: group_id,
            tabs: group.tabs,
        })
    }

    /// Add a new single-tab group after the focused pill (or at `position`).
    /// The caller has already made the view.
    pub fn add_standalone(&mut self, tab: TabId, after: Option<usize>) -> GroupId {
        let id = self.take_group_id();
        let number = self.free_group_number();
        let group = Group::new(id, number, vec![tab]);
        let position = after
            .map(|index| (index + 1).min(self.pills.len()))
            .unwrap_or(self.pills.len());
        self.pills.insert(position, id);
        self.groups.insert(id, group);
        self.selection.selected.insert(position, false);
        self.selection.selected.fill(false);
        self.selection.anchor = position;
        self.focused_tab = tab;
        id
    }

    /// Add a tab to the focused group when it is a split, else as a new pill.
    /// Returns the group it landed in.
    pub fn add_to_focused(&mut self, tab: TabId) -> GroupId {
        let Some(group) = self.focused_group() else {
            return self.add_standalone(tab, None);
        };
        if group.is_split() {
            let id = group.id;
            self.add_tile(id, tab);
            id
        } else {
            let position = self.pill_index(group.id);
            self.add_standalone(tab, position)
        }
    }

    /// This group was a single tab, and several of those can have the same
    /// number. Now it shows the number, so it needs one of its own.
    fn became_split(&mut self, id: GroupId) {
        let number = self.free_group_number_excluding(Some(id));
        if let Some(group) = self.groups.get_mut(&id) {
            group.number = number;
        }
    }

    /// Add a tile to the shortest column of group `id`.
    pub fn add_tile(&mut self, id: GroupId, tab: TabId) -> usize {
        let group = self.groups.get_mut(&id).expect("the group exists");
        let was_split = group.is_split();
        let old = group.layout.columns.clone();
        let column = if group.tabs.is_empty() {
            group.layout.columns = vec![vec![tab]];
            0
        } else if group.tabs.len() == 1 {
            group.layout.columns = split::initial_columns(&[group.tabs[0], tab]);
            1
        } else {
            add_to_shorter(&mut group.layout.columns, tab)
        };
        group.tabs.push(tab);
        group.layout.heights =
            heights_after_change(&old, &group.layout.heights, &group.layout.columns);
        group.layout.widths = widths_after_change(
            group.layout.widths.len(),
            &group.layout.widths,
            &group.layout.columns,
        );
        reorder_tabs(group);
        if !was_split {
            self.became_split(id);
        }
        column
    }

    /// Put `tab` in a new column immediately right of the column holding
    /// `anchor`. A single-tab group becomes its two-column split. The focused
    /// tab is left alone: a preview opens beside the document without taking
    /// the editor's focus.
    pub fn add_tile_beside(
        &mut self,
        id: GroupId,
        tab: TabId,
        anchor: TabId,
    ) -> Result<usize, WorkspaceError> {
        let group = self
            .groups
            .get_mut(&id)
            .ok_or(WorkspaceError::NoSuchGroup(id))?;
        let was_split = group.is_split();
        let old = group.layout.columns.clone();
        let (column, _) = locate(&old, anchor).ok_or(WorkspaceError::NoSuchTab(anchor))?;
        let at = column + 1;
        group.layout.columns.insert(at, vec![tab]);
        group.layout.heights.insert(at, Heights::Default);
        group.layout.widths.insert(at, Width::Default);
        group.tabs.push(tab);
        reorder_tabs(group);
        if !was_split {
            self.became_split(id);
        }
        Ok(at)
    }

    /// A second view of the focused tab's document, as a new tile in the
    /// shortest column.
    pub fn show_in_new_tile(&mut self, tab: TabId) -> Result<(), WorkspaceError> {
        let group = self.focused_group().ok_or(WorkspaceError::EmptyWindow)?.id;
        self.add_tile(group, tab);
        self.focused_tab = tab;
        Ok(())
    }

    /// A new single pill showing the focused tab's document, after its group.
    /// The tile stays where it is.
    pub fn open_in_own_tab(&mut self, tab: TabId) -> Result<(), WorkspaceError> {
        let group = self
            .group_of(self.focused_tab)
            .ok_or(WorkspaceError::EmptyWindow)?;
        if !group.is_split() {
            return Err(WorkspaceError::GroupNotSplit);
        }
        let position = self.pill_index(group.id);
        self.add_standalone(tab, position);
        Ok(())
    }

    /// Add a column at the right end. `new_tab` is used only when every column
    /// has one tile; the caller makes that Untitled view first. Only a new
    /// tab takes focus.
    pub fn add_column(&mut self, new_tab: Option<TabId>) -> Result<(), WorkspaceError> {
        let group_id = self.focused_group().ok_or(WorkspaceError::EmptyWindow)?.id;
        let plan = {
            let group = &self.groups[&group_id];
            add_column_plan(&group.layout.columns)
        };
        let tile = match plan {
            AddColumn::Take(tab) => tab,
            AddColumn::NewTab => new_tab.ok_or(WorkspaceError::NoSuchTab(self.focused_tab))?,
        };
        let group = self.groups.get_mut(&group_id).expect("the group exists");
        let was_split = group.is_split();
        let old = group.layout.columns.clone();
        let new = add_column(&old, tile);
        group.tabs.push(tile);
        group.layout.heights = heights_after_change(&old, &group.layout.heights, &new);
        group.layout.widths = vec![Width::Default; new.len()];
        group.layout.columns = new;
        reorder_tabs(group);
        if !was_split {
            self.became_split(group_id);
        }
        if plan == AddColumn::NewTab {
            self.focused_tab = tile;
        }
        Ok(())
    }

    /// Move the focused tile one step.
    pub fn move_tile(&mut self, direction: FocusDir) -> Result<(), WorkspaceError> {
        let tab = self.focused_tab;
        let group_id = self.group_of(tab).ok_or(WorkspaceError::NoSuchTab(tab))?.id;
        let columns = self.groups[&group_id].layout.columns.clone();
        let new = match direction {
            FocusDir::Left => {
                let (column, _) = locate(&columns, tab).ok_or(WorkspaceError::NoSuchTab(tab))?;
                column
                    .checked_sub(1)
                    .and_then(|target| move_to_column(&columns, tab, Some(target)))
            }
            FocusDir::Right => {
                let (column, _) = locate(&columns, tab).ok_or(WorkspaceError::NoSuchTab(tab))?;
                let target = column + 1;
                if target < columns.len() {
                    move_to_column(&columns, tab, Some(target))
                } else {
                    move_to_column(&columns, tab, None)
                }
            }
            FocusDir::Up => move_within_column(&columns, tab, true),
            FocusDir::Down => move_within_column(&columns, tab, false),
        }
        .ok_or(WorkspaceError::DropRefused)?;
        let group = self.groups.get_mut(&group_id).expect("the group exists");
        group.layout.heights = heights_after_change(&columns, &group.layout.heights, &new);
        group.layout.widths =
            widths_after_change(group.layout.widths.len(), &group.layout.widths, &new);
        group.layout.columns = new;
        reorder_tabs(group);
        self.focused_tab = tab;
        Ok(())
    }

    /// Move the focus one tile left, right, up or down.
    pub fn focus_dir(&mut self, direction: FocusDir) -> Result<(), WorkspaceError> {
        let group = self.focused_group().ok_or(WorkspaceError::EmptyWindow)?;
        let next = neighbour(&group.layout.columns, self.focused_tab, direction)
            .ok_or(WorkspaceError::DropRefused)?;
        self.focused_tab = next;
        Ok(())
    }

    /// Move the focus one tile forwards or backwards in reading order.
    pub fn focus_reading(&mut self, forward: bool) -> Result<(), WorkspaceError> {
        let group = self.focused_group().ok_or(WorkspaceError::EmptyWindow)?;
        let next = reading_order(&group.layout.columns, self.focused_tab, forward)
            .ok_or(WorkspaceError::DropRefused)?;
        self.focused_tab = next;
        Ok(())
    }

    /// Apply a tile drop to the group that holds `from`.
    pub fn apply_tile_drop(&mut self, from: TabId, drop: Drop) -> Result<(), WorkspaceError> {
        let group_id = self
            .group_of(from)
            .ok_or(WorkspaceError::NoSuchTab(from))?
            .id;
        let group = self.groups.get_mut(&group_id).expect("the group exists");
        let old = group.layout.columns.clone();
        let new = apply_drop(&old, from, drop).ok_or(WorkspaceError::DropRefused)?;
        group.layout.heights = heights_after_change(&old, &group.layout.heights, &new);
        group.layout.widths =
            widths_after_change(group.layout.widths.len(), &group.layout.widths, &new);
        group.layout.columns = new;
        reorder_tabs(group);
        self.focused_tab = from;
        Ok(())
    }

    /// The lowest positive number no *split* group uses, ignoring `exclude`.
    /// Only splits show "Group N".
    fn free_group_number_excluding(&self, exclude: Option<GroupId>) -> u32 {
        let mut number = 1;
        while self
            .groups
            .values()
            .any(|group| group.is_split() && Some(group.id) != exclude && group.number == number)
        {
            number += 1;
        }
        number
    }

    fn free_group_number(&self) -> u32 {
        self.free_group_number_excluding(None)
    }

    /// Check the model's invariants.
    pub fn check_invariants(&self) -> Result<(), String> {
        if self.pills.len() != self.selection.selected.len() {
            return Err(format!(
                "{} pills but {} selected flags",
                self.pills.len(),
                self.selection.selected.len()
            ));
        }
        if self.pills.is_empty() {
            return Err("no pills".to_string());
        }
        if self.selection.anchor >= self.pills.len() {
            return Err("the Shift anchor is past the last pill".to_string());
        }
        let mut ids = BTreeSet::new();
        let mut numbers = BTreeSet::new();
        for pill in &self.pills {
            if !ids.insert(pill.raw()) {
                return Err(format!("group {pill} appears twice"));
            }
            let group = self
                .groups
                .get(pill)
                .ok_or_else(|| format!("missing group {pill}"))?;
            if group.tabs.is_empty() {
                return Err(format!("group {pill} has no tabs"));
            }
            if group.is_split() && !numbers.insert(group.number) {
                return Err(format!("group number {} appears twice", group.number));
            }
            let mut tab_ids = BTreeSet::new();
            for tab in &group.tabs {
                if !tab_ids.insert(*tab) {
                    return Err(format!("tab {tab} appears twice in group {pill}"));
                }
            }
            let mut column_ids = BTreeSet::new();
            for (column, heights) in group.layout.columns.iter().zip(&group.layout.heights) {
                let mut count = 0;
                for tab in column {
                    if !column_ids.insert(*tab) {
                        return Err(format!("tab {tab} is in two columns"));
                    }
                    count += 1;
                }
                if let Heights::Hand(values) = heights
                    && values.len() != count
                {
                    return Err(format!(
                        "column has {} heights for {count} tiles",
                        values.len()
                    ));
                }
            }
            if column_ids != tab_ids {
                return Err(format!(
                    "group {pill}'s columns do not hold exactly its tabs"
                ));
            }
            if group.tabs != group.layout.columns.concat() {
                return Err(format!("group {pill}'s tabs are not in column order"));
            }
            if group.layout.columns.len() != group.layout.heights.len()
                || group.layout.columns.len() != group.layout.widths.len()
            {
                return Err(format!("group {pill} has unequal column and size lists"));
            }
            if group.is_split()
                && (group.layout.columns.len() < 2
                    || group.layout.columns.iter().any(Vec::is_empty))
            {
                return Err(format!(
                    "split group {pill} has fewer than two populated columns"
                ));
            }
        }
        if self.group_of(self.focused_tab).is_none() {
            return Err(format!(
                "the focused tab {} is outside the window",
                self.focused_tab
            ));
        }
        if self.groups.len() != self.pills.len() {
            return Err("the window has groups its pills do not list".to_string());
        }
        Ok(())
    }
}

fn locate(columns: &Columns, tab: TabId) -> Option<(usize, usize)> {
    columns.iter().enumerate().find_map(|(column, tiles)| {
        tiles
            .iter()
            .position(|id| *id == tab)
            .map(|row| (column, row))
    })
}

/// A group left with one tab is a normal pill: one one-tile column, default
/// sizes.
fn normalize(groups: &mut BTreeMap<GroupId, Group>, id: GroupId) {
    if let Some(group) = groups.get_mut(&id)
        && group.tabs.len() == 1
    {
        let only = group.tabs[0];
        group.layout = SplitLayout::single(only);
    }
}

fn reorder_tabs(group: &mut Group) {
    let order: Vec<TabId> = group
        .layout
        .columns
        .iter()
        .flat_map(|column| column.iter().copied())
        .collect();
    let mut by_id: BTreeMap<TabId, ()> = group.tabs.iter().map(|id| (*id, ())).collect();
    let mut reordered = Vec::with_capacity(order.len());
    for id in order {
        if by_id.remove(&id).is_some() {
            reordered.push(id);
        }
    }
    reordered.extend(by_id.into_keys());
    group.tabs = reordered;
}
