// SPDX-License-Identifier: GPL-3.0-or-later
//! The workspace model's tests: the n-column rules through the commands.

use super::*;

fn tab(raw: u64) -> TabId {
    TabId::from_raw(raw)
}

fn window(count: u64) -> Window {
    let mut window = Window::new(tab(0));
    for raw in 1..count {
        window.add_standalone(tab(raw), None);
    }
    window
}

fn select(window: &mut Window, indices: &[usize]) {
    window.selection.selected.fill(false);
    for index in indices {
        window.selection.selected[*index] = true;
    }
    window.selection.anchor = indices.first().copied().unwrap_or(0);
}

fn columns(window: &Window) -> Vec<Vec<TabId>> {
    window.focused_group().unwrap().layout.columns.clone()
}

/// One more pane beside the focused one, in one of the three ways there are.
fn add_pane(window: &mut Window, way: usize, new: TabId) {
    let group = window.focused_group().unwrap().id;
    match way {
        0 => window.show_in_new_tile(new).unwrap(),
        1 => {
            // A Markdown preview beside its document.
            window
                .add_tile_beside(group, new, window.focused_tab)
                .unwrap();
        }
        _ => window.add_column(Some(new)).unwrap(),
    }
}

/// A window's groups as a session file has them (`session_state` in gt-ui).
fn saved(window: &Window) -> Vec<RestoredGroup> {
    let group = |pill: &GroupId| {
        let group = &window.groups[pill];
        let place = |tab: &TabId| group.tabs.iter().position(|other| other == tab).unwrap();
        let columns = group.layout.columns.iter();
        RestoredGroup {
            name: group.name.clone(),
            number: group.number,
            tabs: group.tabs.clone(),
            columns: columns
                .map(|column| column.iter().map(place).collect())
                .collect(),
            heights: group.layout.heights.clone(),
            widths: group.layout.widths.clone(),
        }
    };
    window.pills.iter().map(group).collect()
}

#[test]
fn a_new_window_has_one_pill_and_one_column() {
    let window = Window::new(tab(0));
    assert_eq!(window.pills.len(), 1);
    assert_eq!(window.focused_tab, tab(0));
    assert_eq!(columns(&window), vec![vec![tab(0)]]);
    assert!(window.check_invariants().is_ok());
}

#[test]
fn splitting_four_pills_makes_two_balanced_columns() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    let group = window.group_split().unwrap();
    assert_eq!(window.pills.len(), 1);
    assert_eq!(window.focused_group().map(|g| g.id), Some(group));
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1), tab(3)]]
    );
    assert_eq!(window.order(), vec![tab(0), tab(2), tab(1), tab(3)]);
    assert_eq!(window.focused_tab, tab(0));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn splitting_needs_two_selected_tabs() {
    let mut window = window(3);
    select(&mut window, &[0]);
    assert_eq!(
        window.group_split(),
        Err(WorkspaceError::NotEnoughTabs { selected: 1 })
    );
}

#[test]
fn splitting_a_selected_pill_and_a_split_merges_all_their_tiles() {
    let mut window = window(5);
    select(&mut window, &[0, 1, 2]);
    window.group_split().unwrap();
    // The split is pill 0; pills 1 and 2 are the two tabs left.
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    assert_eq!(window.pills.len(), 2);
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(1)], vec![tab(2), tab(3)]]
    );
}

#[test]
fn add_tab_to_a_single_pill_makes_a_split() {
    let mut window = window(2);
    window.focus_tab(tab(1)).unwrap();
    window.group_add_tab(0).unwrap();
    assert_eq!(window.pills.len(), 1);
    assert_eq!(columns(&window), vec![vec![tab(0)], vec![tab(1)]]);
    assert_eq!(window.focused_tab, tab(1));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn add_tab_to_a_split_uses_the_shortest_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.add_standalone(tab(4), None);
    window.focus_tab(tab(4)).unwrap();
    window.group_add_tab(0).unwrap();
    assert_eq!(window.pills.len(), 1);
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(4)], vec![tab(1), tab(3)],]
    );
}

#[test]
fn closing_a_tile_rebalances_and_removes_an_empty_column() {
    let mut window = window(6);
    select(&mut window, &[0, 1, 2, 3, 4, 5]);
    window.group_split().unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(4)], vec![tab(1), tab(3), tab(5)]]
    );
    window.tab_close(tab(5)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(4)], vec![tab(1), tab(3)]]
    );
    window.tab_close(tab(4)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1), tab(3)]]
    );
    assert!(window.check_invariants().is_ok());
}

/// A window with one group, as a session file has it.
fn one_group(tabs: &[u64], places: &[&[usize]]) -> Window {
    let group = RestoredGroup {
        name: None,
        number: 1,
        tabs: tabs.iter().copied().map(tab).collect(),
        columns: places.iter().map(|column| column.to_vec()).collect(),
        heights: vec![Heights::Default; places.len()],
        widths: vec![Width::Default; places.len()],
    };
    Window::restored(vec![group], tab(tabs[0])).unwrap()
}

#[test]
fn a_pane_that_moves_over_keeps_its_place_after_a_restart() {
    let mut window = one_group(&[0, 1, 2, 3, 4, 5, 6], &[&[0, 1], &[2, 3], &[4, 5, 6]]);
    // The first column gets the bottom one of the third.
    window.tab_close(tab(1)).unwrap();
    let expected = [[tab(0), tab(6)], [tab(2), tab(3)], [tab(4), tab(5)]];
    assert_eq!(columns(&window), expected);
    assert_eq!(window.order(), expected.concat());
    let again = Window::restored(saved(&window), window.focused_tab).unwrap();
    assert_eq!(columns(&again), expected);

    // The same when it is moved to another group.
    let mut window = one_group(&[0, 1, 2, 3, 4, 5, 6], &[&[0, 1], &[2, 3], &[4, 5, 6]]);
    window.add_standalone(tab(9), None);
    window.focus_tab(tab(1)).unwrap();
    window.group_add_tab(1).unwrap();
    assert_eq!(window.order()[..6], expected.concat());
    window.check_invariants().unwrap();
}

/// Up to 0.1.4 the tabs in a session file weren't always in the order of the
/// columns.
#[test]
fn a_session_window_puts_each_pane_where_the_columns_say() {
    let window = one_group(&[0, 2, 3, 4, 5, 6], &[&[0, 5], &[1, 2], &[3, 4]]);
    let expected = [[tab(0), tab(6)], [tab(2), tab(3)], [tab(4), tab(5)]];
    assert_eq!(columns(&window), expected);
    assert_eq!(window.order(), expected.concat());
}

#[test]
fn closing_the_last_tile_of_a_group_is_the_groups_job() {
    let mut window = Window::new(tab(0));
    assert_eq!(window.tab_close(tab(0)), Err(WorkspaceError::LastInGroup));
}

#[test]
fn closing_a_split_drops_to_a_single_pill() {
    let mut window = window(2);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    window.tab_close(tab(1)).unwrap();
    assert_eq!(columns(&window), vec![vec![tab(0)]]);
    assert!(!window.focused_group().unwrap().is_split());
    assert!(window.check_invariants().is_ok());
}

#[test]
fn group_close_removes_every_tab_and_focuses_the_next_pill() {
    let mut window = window(3);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    let closed = window.group_close().unwrap();
    assert_eq!(closed.tabs, vec![tab(0), tab(1)]);
    assert_eq!(window.pills.len(), 1);
    assert_eq!(window.focused_tab, tab(2));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn the_last_group_cannot_be_closed_by_the_group_command() {
    let mut window = Window::new(tab(0));
    assert_eq!(window.group_close(), Err(WorkspaceError::LastGroup));
}

#[test]
fn add_column_moves_the_longest_bottom_tile_and_keeps_focus() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    // 2 + 2. Add one column: the rightmost longest column (the right one
    // here) gives its bottom tile, tab 3.
    window.focus_tab(tab(1)).unwrap();
    window.add_column(None).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1)], vec![tab(3)]]
    );
    assert_eq!(window.focused_tab, tab(1));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn add_column_with_all_singles_focuses_the_new_untitled_tab() {
    let mut window = window(2);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    assert_eq!(
        window.add_column(None),
        Err(WorkspaceError::NoSuchTab(tab(0)))
    );
    window.add_column(Some(tab(2))).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0)], vec![tab(1)], vec![tab(2)]]
    );
    assert_eq!(window.focused_tab, tab(2));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn moving_a_tile_right_moves_it_to_the_bottom_and_the_edge_makes_a_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.focus_tab(tab(0)).unwrap();
    window.move_tile(FocusDir::Right).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(2)], vec![tab(1), tab(3), tab(0)]]
    );
    window.focus_tab(tab(0)).unwrap();
    window.move_tile(FocusDir::Right).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(2)], vec![tab(1), tab(3)], vec![tab(0)]]
    );
    assert!(window.check_invariants().is_ok());
}

#[test]
fn moving_a_tile_left_and_up_and_down_obeys_the_edges() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.focus_tab(tab(3)).unwrap();
    window.move_tile(FocusDir::Left).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(3)], vec![tab(1)]]
    );
    window.focus_tab(tab(3)).unwrap();
    window.move_tile(FocusDir::Up).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(3), tab(2)], vec![tab(1)]]
    );
    window.move_tile(FocusDir::Down).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(3)], vec![tab(1)]]
    );
    assert_eq!(
        window.move_tile(FocusDir::Left),
        Err(WorkspaceError::DropRefused)
    );
}

#[test]
fn focus_moves_between_tiles() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.focus_tab(tab(0)).unwrap();
    window.focus_dir(FocusDir::Right).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.focus_dir(FocusDir::Down).unwrap();
    assert_eq!(window.focused_tab, tab(3));
    window.focus_dir(FocusDir::Up).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.focus_dir(FocusDir::Left).unwrap();
    assert_eq!(window.focused_tab, tab(0));
    assert!(window.focus_dir(FocusDir::Left).is_err());
}

#[test]
fn a_tile_added_beside_a_document_makes_a_new_column_to_its_right() {
    let mut window = Window::new(tab(0));
    let group = window.focused_group().unwrap().id;
    assert_eq!(window.add_tile_beside(group, tab(1), tab(0)), Ok(1));
    assert_eq!(columns(&window), vec![vec![tab(0)], vec![tab(1)]]);
    assert_eq!(window.focused_tab, tab(0));
    assert!(window.focused_group().unwrap().is_split());

    let mut window = Window::new(tab(0));
    window.add_standalone(tab(1), None);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    let first = window.focused_group().unwrap().id;
    window.add_tile_beside(first, tab(2), tab(0)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0)], vec![tab(2)], vec![tab(1)]]
    );
    assert_eq!(window.focused_tab, tab(0));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn every_split_has_a_number_of_its_own() {
    // The first split is Group 1 in any case, so each way also comes second and
    // third.
    for first in 0..3 {
        let mut window = window(3);
        for pill in 0..3 {
            window.pill_click(pill).unwrap();
            add_pane(&mut window, (first + pill) % 3, tab(10 + pill as u64));
            let group = window.focused_group().unwrap();
            assert!(group.is_split());
            assert_eq!(group.title(), format!("Group {}", pill + 1));
            window.check_invariants().unwrap();
        }
    }
}

#[test]
fn show_in_new_tile_adds_the_same_tab_id_to_the_shortest_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    // A second view is a fresh TabId; the document is the caller's.
    window.show_in_new_tile(tab(9)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(9)], vec![tab(1), tab(3)],]
    );
    assert_eq!(window.focused_tab, tab(9));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn open_in_own_tab_adds_a_single_pill_after_the_split() {
    let mut window = window(2);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    window.add_standalone(tab(2), None);
    window.focus_tab(tab(0)).unwrap();
    window.open_in_own_tab(tab(9)).unwrap();
    assert_eq!(window.pills.len(), 3);
    assert_eq!(window.order(), vec![tab(0), tab(1), tab(9), tab(2)]);
    assert_eq!(window.focused_tab, tab(9));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn an_open_in_own_tab_from_a_single_pill_is_refused() {
    let mut window = Window::new(tab(0));
    assert_eq!(
        window.open_in_own_tab(tab(1)),
        Err(WorkspaceError::GroupNotSplit)
    );
}

#[test]
fn selection_is_cleared_after_a_group_command() {
    let mut window = window(3);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    assert!(!window.selection.any());
    assert_eq!(window.selection.anchor, 0);
}

#[test]
fn a_plain_ctrl_and_shift_click_update_the_pill_selection() {
    let mut window = window(4);
    window.pill_click(1).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.pill_ctrl_click(2).unwrap();
    assert!(window.selection.selected[2]);
    window.pill_shift_click(0).unwrap();
    assert_eq!(window.selection.selected, vec![true, true, false, false]);
}

#[test]
fn moving_a_pill_reorders_the_strip_and_the_selection() {
    let mut window = window(3);
    window.pill_move(0, 2).unwrap();
    assert_eq!(window.order(), vec![tab(1), tab(2), tab(0)]);
    assert!(window.check_invariants().is_ok());
}

#[test]
fn a_tile_drop_can_make_a_new_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window
        .apply_tile_drop(tab(0), Drop::NewColumn { at: 2 })
        .unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(2)], vec![tab(1), tab(3)], vec![tab(0)]]
    );
    assert!(window.check_invariants().is_ok());
}

#[test]
fn a_session_window_restores_three_columns_and_hand_sizes() {
    let restored = Window::restored(
        vec![
            RestoredGroup {
                name: Some("Build & test".to_string()),
                number: 1,
                tabs: vec![tab(0), tab(1), tab(2), tab(3)],
                columns: vec![vec![0, 1], vec![2], vec![3]],
                heights: vec![
                    Heights::Hand(vec![420, 260]),
                    Heights::Hand(vec![310]),
                    Heights::Default,
                ],
                widths: vec![Width::Hand(700), Width::Hand(600), Width::Default],
            },
            RestoredGroup {
                name: None,
                number: 2,
                tabs: vec![tab(4)],
                columns: vec![vec![0]],
                heights: vec![Heights::Default],
                widths: vec![Width::Default],
            },
        ],
        tab(2),
    )
    .expect("a valid session window");
    assert_eq!(restored.pills.len(), 2);
    assert_eq!(
        restored.order(),
        vec![tab(0), tab(1), tab(2), tab(3), tab(4)]
    );
    assert_eq!(restored.focused_tab, tab(2));
    assert_eq!(
        columns(&restored),
        vec![vec![tab(0), tab(1)], vec![tab(2)], vec![tab(3)]]
    );
    let group = restored.focused_group().unwrap();
    assert_eq!(group.name.as_deref(), Some("Build & test"));
    assert_eq!(group.layout.heights[0], Heights::Hand(vec![420, 260]));
    assert_eq!(group.layout.widths[0], Width::Hand(700));
    assert!(restored.check_invariants().is_ok());
}

/// Up to 0.1.4 two splits could have the same number, and session files have
/// them like that.
#[test]
fn a_session_window_with_the_same_number_twice_keeps_its_columns() {
    let split = |number: u32, first: u64| RestoredGroup {
        name: None,
        number,
        tabs: vec![tab(first), tab(first + 1), tab(first + 2)],
        columns: vec![vec![0, 1], vec![2]],
        heights: vec![Heights::Hand(vec![420, 260]), Heights::Default],
        widths: vec![Width::Hand(700), Width::Default],
    };
    let groups = vec![split(1, 0), split(1, 3), split(2, 6), split(1, 9)];
    let restored = Window::restored(groups.clone(), tab(4)).expect("a window");
    restored.check_invariants().unwrap();
    assert_eq!(restored.focused_tab, tab(4));

    let mut again = saved(&restored);
    let numbers: Vec<u32> = again.iter().map(|group| group.number).collect();
    assert_eq!(numbers, [1, 3, 2, 4], "the first Group 1 and Group 2 stay");
    for (group, before) in again.iter_mut().zip(&groups) {
        group.number = before.number;
    }
    assert_eq!(again, groups, "nothing else is different");
}

#[test]
fn a_window_comes_back_the_same_whatever_was_done_to_it() {
    // The same steps in every run, but any kind of them.
    let mut dice = 7_u32;
    let mut roll = |sides: usize| {
        dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (dice >> 16) as usize % sides
    };
    let mut several = 0;
    for _ in 0..200 {
        let mut window = window(6);
        for step in 0..30 {
            let new = tab(100 + step);
            let pill = roll(window.pills.len());
            let order = window.order();
            let any_tab = order[roll(order.len())];
            // A step that can't be taken changes nothing.
            let _ = match roll(11) {
                way @ 0..=2 => {
                    window.pill_click(pill).unwrap();
                    add_pane(&mut window, way, new);
                    Ok(())
                }
                3 => window.group_add_tab(pill),
                4 => window.move_tile(FocusDir::Right),
                5 => window.focus_tab(any_tab),
                6 => window.open_in_own_tab(new),
                7 => window.group_rename("Tests"),
                8 => window.tab_close(any_tab).map(drop),
                9 => {
                    window.pill_ctrl_click(pill).unwrap();
                    window.group_split().map(drop)
                }
                _ => {
                    let id = window.focused_group().unwrap().id;
                    let group = window.groups.get_mut(&id).unwrap();
                    group.layout.widths[0] = Width::Hand(300 + step as i32);
                    let count = group.layout.columns[0].len();
                    group.layout.heights[0] = Heights::Hand(vec![200; count]);
                    normalize(&mut window.groups, id);
                    Ok(())
                }
            };
            window.check_invariants().unwrap();
        }
        let again = Window::restored(saved(&window), window.focused_tab).expect("a window");
        assert_eq!(saved(&again), saved(&window));
        assert_eq!(again.focused_tab, window.focused_tab);
        let splits = window.groups.values().filter(|group| group.is_split());
        several += usize::from(splits.count() > 1);
    }
    assert!(several > 100, "only {several} of them had several groups");
}

#[test]
fn a_session_window_refuses_columns_that_do_not_name_every_tab() {
    let error = Window::restored(
        vec![RestoredGroup {
            name: None,
            number: 1,
            tabs: vec![tab(0), tab(1)],
            columns: vec![vec![0]],
            heights: vec![Heights::Default],
            widths: vec![Width::Default],
        }],
        tab(0),
    )
    .unwrap_err();
    assert!(error.contains("columns"), "{error}");
}

#[test]
fn adding_a_tile_to_a_split_group_keeps_the_invariants() {
    let mut window = window(3);
    select(&mut window, &[0, 1, 2]);
    window.group_split().unwrap();
    let group = window.focused_group().unwrap().id;
    window.add_tile(group, tab(9));
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1), tab(9)]]
    );
    assert!(window.check_invariants().is_ok());
}
