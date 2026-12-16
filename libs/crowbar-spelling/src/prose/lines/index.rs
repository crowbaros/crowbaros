// SPDX-License-Identifier: MIT

use super::super::{Context, Region};
use std::ops::Range;

const CAPACITY: usize = 512;
const PARAGRAPH: Context = Context {
    region: Region::Paragraph,
    list_indent: 0,
    quotes: 0,
    quoted_list: None,
};

#[derive(Clone, Debug)]
enum State {
    Text,
    Paragraph,
    Other(Box<Context>),
}

impl State {
    fn new(context: Context) -> Self {
        if context == Context::default() {
            Self::Text
        } else if context == PARAGRAPH {
            Self::Paragraph
        } else {
            Self::Other(Box::new(context))
        }
    }

    fn get(&self) -> Context {
        match self {
            Self::Text => Context::default(),
            Self::Paragraph => PARAGRAPH,
            Self::Other(other) => **other,
        }
    }
}

#[derive(Clone, Debug)]
struct Block {
    start: usize,
    entries: Vec<(usize, State)>,
}

impl Block {
    fn normalize(&mut self) {
        let delta = self.entries[0].0;
        self.start += delta;
        for (at, _) in &mut self.entries {
            *at -= delta;
        }
    }

    fn split(&mut self, at: usize) -> Self {
        let mut right = Self {
            start: self.start,
            entries: self.entries.split_off(at),
        };
        right.normalize();
        right
    }
}

#[derive(Clone, Default, Debug)]
pub(super) struct Index(Vec<Block>);

impl Index {
    pub(super) fn last(&self, row: usize) -> Option<(usize, Context)> {
        let i = self.0.partition_point(|b| b.start <= row).checked_sub(1)?;
        let block = &self.0[i];
        let end = block.entries.partition_point(|(at, _)| *at <= row - block.start);
        let (at, state) = &block.entries[end - 1];
        Some((block.start + at, state.get()))
    }

    pub(super) fn set(&mut self, row: usize, value: Option<Context>) -> Option<Context> {
        let Some(i) = self.0.partition_point(|b| b.start <= row).checked_sub(1) else {
            if let Some(context) = value {
                if let Some(block) = self.0.first_mut().filter(|b| b.entries.len() < CAPACITY) {
                    for (at, _) in &mut block.entries {
                        *at += block.start - row;
                    }
                    block.start = row;
                    block.entries.insert(0, (0, State::new(context)));
                } else {
                    self.0.insert(
                        0,
                        Block {
                            start: row,
                            entries: vec![(0, State::new(context))],
                        },
                    );
                }
            }
            return None;
        };
        let block = &mut self.0[i];
        let offset = row - block.start;
        match block.entries.binary_search_by_key(&offset, |entry| entry.0) {
            Ok(pos) => {
                let old = block.entries[pos].1.get();
                if let Some(context) = value {
                    if old != context {
                        block.entries[pos].1 = State::new(context);
                    }
                } else {
                    block.entries.remove(pos);
                    if block.entries.is_empty() {
                        self.0.remove(i);
                    } else if pos == 0 {
                        block.normalize();
                    }
                }
                Some(old)
            }
            Err(pos) => {
                if let Some(context) = value {
                    block.entries.insert(pos, (offset, State::new(context)));
                    if block.entries.len() > CAPACITY {
                        let right = block.split(CAPACITY / 2);
                        self.0.insert(i + 1, right);
                    }
                }
                None
            }
        }
    }

    fn split_after(&mut self, row: usize) -> usize {
        let end = self.0.partition_point(|b| b.start <= row);
        if end == 0 {
            return 0;
        }
        let block = &mut self.0[end - 1];
        let pos = block.entries.partition_point(|(at, _)| *at <= row - block.start);
        if pos == block.entries.len() {
            return end;
        }
        let right = block.split(pos);
        self.0.insert(end, right);
        end
    }

    pub(super) fn shift(&mut self, old: &Range<usize>, inserted: usize) {
        let first = self.split_after(old.start);
        let last = self.split_after(old.end);
        self.0.drain(first..last);
        for block in &mut self.0[first..] {
            block.start = block.start - old.len() + inserted;
        }
        if first > 0
            && first < self.0.len()
            && self.0[first - 1].entries.len() + self.0[first].entries.len() <= CAPACITY
        {
            let right = self.0.remove(first);
            let left = &mut self.0[first - 1];
            let delta = right.start - left.start;
            left.entries
                .extend(right.entries.into_iter().map(|(at, state)| (at + delta, state)));
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
}
