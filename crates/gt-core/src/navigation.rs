// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-window jump history for file locations.

use std::path::PathBuf;

const LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub start: (u32, u32),
    pub end: (u32, u32),
}

#[derive(Default)]
pub struct History {
    entries: Vec<Place>,
    current: usize,
}

impl History {
    pub fn record(&mut self, origin: Option<Place>, target: Place) {
        if origin.as_ref() == Some(&target) {
            return;
        }
        self.entries.truncate(self.current + 1);
        if let Some(origin) = origin
            && self.entries.last() != Some(&origin)
        {
            self.entries.push(origin);
        }
        if self.entries.last() != Some(&target) {
            self.entries.push(target);
        }
        let excess = self.entries.len().saturating_sub(LIMIT);
        self.entries.drain(..excess);
        self.current = self.entries.len().saturating_sub(1);
    }

    pub fn step(&mut self, forward: bool) -> Option<&Place> {
        let next = if forward {
            self.current.checked_add(1)?
        } else {
            self.current.checked_sub(1)?
        };
        let place = self.entries.get(next)?;
        self.current = next;
        Some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(line: u32) -> Place {
        Place {
            path: format!("/tmp/{line}.rs").into(),
            start: (line, 0),
            end: (line, 1),
        }
    }

    #[test]
    fn steps_both_ways_and_a_new_jump_drops_the_forward_branch() {
        let mut history = History::default();
        assert!(history.step(false).is_none());
        history.record(Some(place(1)), place(2));
        history.record(Some(place(2)), place(3));
        assert_eq!(history.step(false), Some(&place(2)));
        assert_eq!(history.step(true), Some(&place(3)));
        assert_eq!(history.step(false), Some(&place(2)));
        history.record(Some(place(2)), place(4));
        assert!(history.step(true).is_none());
        assert_eq!(history.step(false), Some(&place(2)));
        assert_eq!(history.step(false), Some(&place(1)));
    }

    #[test]
    fn retains_the_latest_hundred_entries() {
        let mut history = History::default();
        for line in 1..=110 {
            history.record(Some(place(line - 1)), place(line));
        }
        for line in (11..110).rev() {
            assert_eq!(history.step(false), Some(&place(line)));
        }
        assert!(history.step(false).is_none());
    }
}
