// SPDX-License-Identifier: MIT

use super::Context;
use std::{collections::VecDeque, ops::Range};

mod index;

#[derive(Clone, Debug)]
struct Pending {
    rows: Range<usize>,
    suffix: Context,
}

/// Context changes at line boundaries. The document and all word ranges stay with the caller.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    len: usize,
    changes: index::Index,
    pending: VecDeque<Pending>,
}

impl Lines {
    /// The state entering a line. While scanning, this is valid through the first pending row.
    pub fn before(&self, line: usize) -> Context {
        self.changes.last(line).map_or_else(Context::default, |(_, c)| c)
    }

    /// Replace whole lines in a settled snapshot and scan until the old suffix agrees.
    /// Returns the revisited range, or `None` for an invalid edit or an unfinished batch.
    pub fn replace(
        &mut self,
        old: Range<usize>,
        inserted: usize,
        mut scan: impl FnMut(usize, Context) -> Context,
    ) -> Option<Range<usize>> {
        if !self.pending.is_empty() {
            return None;
        }
        let start = old.start;
        self.invalidate(old, inserted)?;
        let mut end = start;
        self.scan_pending(|row, context| {
            end = row + 1;
            Some(scan(row, context))
        });
        Some(start..end)
    }

    /// Record a whole-line replacement, including during a partial scan.
    /// Returns `None` without changing state if the edit is outside this snapshot.
    pub fn invalidate(&mut self, old: Range<usize>, inserted: usize) -> Option<()> {
        if old.start > old.end || old.end > self.len {
            return None;
        }
        let len = (self.len - old.len()).checked_add(inserted)?;
        let shift = |row: usize| row - old.len() + inserted;
        let first = self.pending.partition_point(|p| p.rows.end < old.start);
        let last = self.pending.partition_point(|p| p.rows.start <= old.end);
        let start = self
            .pending
            .get(first)
            .map_or(old.start, |p| old.start.min(p.rows.start));
        let (end, suffix) = match last.checked_sub(1).and_then(|i| self.pending.get(i)) {
            None => (old.end, self.before(old.end)),
            Some(p) if p.rows.end >= old.end => (p.rows.end, p.suffix),
            Some(p) => {
                let context = self
                    .changes
                    .last(old.end)
                    .filter(|(at, _)| *at > p.rows.end)
                    .map_or(p.suffix, |(_, c)| c);
                (old.end, context)
            }
        };
        self.pending.drain(first..last);
        if inserted != old.len() {
            for p in self.pending.range_mut(first..) {
                p.rows = shift(p.rows.start)..shift(p.rows.end);
            }
            self.changes.shift(&old, inserted);
        }
        self.len = len;
        self.pending.insert(
            first,
            Pending {
                rows: start..shift(end),
                suffix,
            },
        );
        self.settle();
        Some(())
    }

    /// The next row that needs scanning, if any.
    pub fn pending(&self) -> Option<usize> {
        self.pending.front().map(|p| p.rows.start)
    }

    /// Visit affected rows in order. Return `None` to yield before a row and resume it later.
    pub fn scan_pending(&mut self, mut scan: impl FnMut(usize, Context) -> Option<Context>) {
        while let Some(row) = self.pending() {
            let context = self.before(row);
            let Some(next) = scan(row, context) else { break };
            let previous = self.changes.set(row + 1, (next != context).then_some(next));
            let current = &mut self.pending[0];
            if current.rows.is_empty() {
                current.suffix = previous.unwrap_or(current.suffix);
                current.rows.end += 1;
            }
            current.rows.start += 1;
            self.settle();
        }
    }

    fn settle(&mut self) {
        while let Some(p) = self.pending.front() {
            let row = p.rows.start;
            if row == self.len
                || self.pending.get(1).is_some_and(|other| other.rows.start == row)
                || (p.rows.is_empty() && self.before(row) == p.suffix)
            {
                self.pending.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prose::Prose;

    #[test]
    fn inserting_a_newline_shifts_dense_markdown_in_blocks() {
        let mut lines = Lines::default();
        let rows = 200_000;
        let paragraph = Prose::Markdown.scan_line(Context::default(), "notes", |_| {});
        lines
            .replace(
                0..0,
                rows,
                |row, _| {
                    if row % 2 == 0 { paragraph } else { Context::default() }
                },
            )
            .unwrap();
        let revisited = lines.replace(0..1, 2, |row, before| {
            Prose::Markdown.scan_line(before, if row == 0 { "" } else { "notes" }, |_| {})
        });
        assert_eq!(revisited, Some(0..2));
        assert_eq!(lines.before(rows), paragraph);
        assert_eq!(lines.before(rows + 1), Context::default());
        assert!(lines.changes.len() < rows / 100);
    }
}
