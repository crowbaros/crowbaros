// SPDX-License-Identifier: MIT

use super::Context;
use std::{collections::BTreeMap, ops::Range};

/// Context changes at line boundaries. The document and all word ranges stay with the caller.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    len: usize,
    changes: BTreeMap<usize, Context>,
}

impl Lines {
    /// The state entering a line, or after the document for the one-past-last line.
    pub fn before(&self, line: usize) -> Context {
        self.changes
            .range(..=line)
            .next_back()
            .map_or_else(Context::default, |(_, &c)| c)
    }

    /// Replace whole lines, visiting inserted lines and as much of the old suffix as
    /// changes context. The callback reads a new line and returns its outgoing state.
    /// Returns the revisited line range, or `None` for an edit outside this snapshot.
    pub fn replace(
        &mut self,
        old: Range<usize>,
        inserted: usize,
        mut scan: impl FnMut(usize, Context) -> Context,
    ) -> Option<Range<usize>> {
        if old.start > old.end || old.end > self.len {
            return None;
        }
        let len = (self.len - old.len()).checked_add(inserted)?;
        let end = old.start + inserted;
        let mut context = self.before(old.start);
        let mut previous = self.before(old.end);
        if old.end != end {
            let suffix = self.changes.split_off(&(old.start + 1));
            self.changes.extend(
                suffix
                    .into_iter()
                    .filter(|(line, _)| *line > old.end)
                    .map(|(line, state)| (end + (line - old.end), state)),
            );
        }
        self.len = len;
        let mut row = old.start;
        while row < len && (row < end || context != previous) {
            let was = self.changes.remove(&(row + 1));
            if row >= end
                && let Some(state) = was
            {
                previous = state;
            }
            let next = scan(row, context);
            if next != context {
                self.changes.insert(row + 1, next);
            }
            context = next;
            row += 1;
        }
        Some(old.start..row)
    }
}
