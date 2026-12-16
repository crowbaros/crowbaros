// SPDX-License-Identifier: MIT

use crowbar_spelling::{
    Check, Checker, IgnoredWords,
    prose::{Context, Lines, Prose},
};
use gpui_component::{Rope, RopeExt, input::InputEdit};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    ops::Range,
};

const BATCH_BYTES: usize = 64 * 1024;
const BATCH_ROWS: usize = 256;
const CACHE_WORDS: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Finding {
    pub range: Range<usize>,
    pub learned: bool,
}

#[derive(Default)]
struct Vocabulary {
    checked: HashMap<Box<str>, Check>,
}

impl Vocabulary {
    fn check(&mut self, word: &str, checker: &Checker) -> Check {
        if let Some(&check) = self.checked.get(word) {
            return check;
        }
        let check = checker.check(word);
        if check != Check::Skip && self.checked.len() < CACHE_WORDS {
            self.checked.insert(word.into(), check);
        }
        check
    }
}

#[derive(Default)]
struct Budget {
    rows: usize,
    bytes: usize,
}

impl Budget {
    fn take(&mut self, bytes: usize) -> bool {
        if self.rows >= BATCH_ROWS || self.bytes + bytes.min(BATCH_BYTES) > BATCH_BYTES {
            return false;
        }
        self.rows += 1;
        self.bytes += bytes.min(BATCH_BYTES);
        true
    }
}

pub(super) struct Scan {
    format: Prose,
    lines: Lines,
    viewport: BTreeMap<usize, Vec<Finding>>,
    deferred: VecDeque<Range<usize>>,
    vocabulary: Vocabulary,
}

pub(super) struct Batch {
    pub page: Option<Vec<Finding>>,
    pub more: bool,
    #[cfg(test)]
    budget: Budget,
}

pub(super) struct Document<'a> {
    pub text: &'a Rope,
    pub checker: &'a Checker,
    pub ignored: &'a IgnoredWords,
}

impl Scan {
    pub(super) fn new(format: Prose, rows: usize) -> Self {
        let mut lines = Lines::default();
        lines.invalidate(0..0, rows);
        Self {
            format,
            lines,
            viewport: BTreeMap::new(),
            deferred: VecDeque::new(),
            vocabulary: Vocabulary::default(),
        }
    }

    pub(super) fn refresh(&mut self) {
        self.viewport.clear();
    }

    pub(super) fn edited(&mut self, edit: InputEdit) -> Option<()> {
        let first = edit.start_position.row;
        let old_end = edit.old_end_position.row + 1;
        let new_end = edit.new_end_position.row + 1;
        self.lines.invalidate(first..old_end, new_end - first)?;
        let suffix = self.viewport.split_off(&first);
        for (row, findings) in suffix {
            if row >= old_end {
                self.viewport.insert(row - old_end + new_end, findings);
            }
        }
        for range in &mut self.deferred {
            let shift = |row: usize| {
                if row <= first {
                    row
                } else {
                    row.max(old_end) - old_end + new_end
                }
            };
            *range = shift(range.start)..shift(range.end);
        }
        Some(())
    }

    pub(super) fn batch(&mut self, doc: Document<'_>, view: Range<usize>, need_page: bool) -> Batch {
        let mut pass = Pass {
            doc,
            format: self.format,
            vocabulary: &mut self.vocabulary,
            budget: Budget::default(),
        };
        let lines = &mut self.lines;
        let viewport = &mut self.viewport;
        let deferred = &mut self.deferred;
        viewport.retain(|&row, _| view.contains(&row));
        lines.scan_pending(|row, context| {
            if need_page && row >= view.end {
                return None;
            }
            if need_page && row < view.start {
                let next = pass.line(row, context, Mode::Context)?;
                if let Some(span) = deferred.back_mut().filter(|span| span.end == row) {
                    span.end += 1;
                } else {
                    deferred.push_back(row..row + 1);
                }
                return Some(next);
            }
            let mode = if view.contains(&row) {
                Mode::Visible(viewport)
            } else {
                Mode::Check
            };
            pass.line(row, context, mode)
        });
        let ready = lines.pending().is_none_or(|row| row >= view.end);
        if need_page && ready {
            for row in view.clone() {
                if !viewport.contains_key(&row) && pass.line(row, lines.before(row), Mode::Visible(viewport)).is_none()
                {
                    break;
                }
            }
        } else if !need_page && lines.pending().is_none() {
            while let Some(span) = deferred.front_mut() {
                if span.start == span.end {
                    deferred.pop_front();
                    continue;
                }
                let row = span.start;
                if !view.contains(&row) && pass.line(row, lines.before(row), Mode::Check).is_none() {
                    break;
                }
                span.start += 1;
            }
        }
        let page = (need_page && ready && viewport.len() == view.len()).then(|| {
            let mut page = Vec::new();
            for (&row, findings) in viewport.iter() {
                let start = pass.doc.text.line_start_offset(row);
                for f in findings {
                    page.push(Finding {
                        range: start + f.range.start..start + f.range.end,
                        learned: f.learned,
                    });
                }
            }
            page
        });
        let more = need_page && page.is_none() || lines.pending().is_some() || !deferred.is_empty();
        Batch {
            page,
            more,
            #[cfg(test)]
            budget: pass.budget,
        }
    }
}

struct Pass<'a> {
    doc: Document<'a>,
    format: Prose,
    vocabulary: &'a mut Vocabulary,
    budget: Budget,
}

enum Mode<'a> {
    Context,
    Check,
    Visible(&'a mut BTreeMap<usize, Vec<Finding>>),
}

impl Pass<'_> {
    fn line(&mut self, row: usize, context: Context, mode: Mode<'_>) -> Option<Context> {
        let line = self.doc.text.slice_line(row);
        if !self.budget.take(line.len()) {
            return None;
        }
        let mut findings = Vec::new();
        let mut text = line
            .slice(..line.floor_char_boundary(line.len().min(BATCH_BYTES)))
            .to_string();
        let complete = if text.len() < line.len() {
            text.push('\0');
            text.rfind(char::is_whitespace).unwrap_or(0)
        } else {
            text.len()
        };
        let next = self.format.scan_line(context, &text, |range| {
            if range.end > complete || matches!(mode, Mode::Context) {
                return;
            }
            let word = &text[range.clone()];
            let check = self.vocabulary.check(word, self.doc.checker);
            if matches!(mode, Mode::Visible(_))
                && (check == Check::Learned || check == Check::Misspelled && !self.doc.ignored.contains(word))
            {
                findings.push(Finding {
                    range,
                    learned: check == Check::Learned,
                });
            }
        });
        if let Mode::Visible(viewport) = mode {
            viewport.insert(row, findings);
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests;
