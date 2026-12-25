// SPDX-License-Identifier: MIT
//! The text of a field as it was last drawn: one row, or the rows it wrapped to.

use gpui::{Font, Pixels, Point, SharedString, TextAlign, TextRun, TruncateFrom, Window, WrappedLine, point, px};

#[derive(Debug)]
pub(super) struct Rows {
    line: WrappedLine,
    starts: Vec<usize>,
    height: Pixels,
    most: Option<Pixels>,
}

impl Rows {
    pub(super) fn shape(
        text: SharedString,
        font_size: Pixels,
        runs: &[TextRun],
        wrap: Option<Pixels>,
        height: Pixels,
        window: &Window,
    ) -> Self {
        let text = if text.contains('\n') {
            text.replace('\n', " ").into()
        } else {
            text
        };
        let shaped = window.text_system().shape_text(text, font_size, runs, wrap, None);
        let line = shaped
            .ok()
            .and_then(|lines| lines.into_iter().next())
            .unwrap_or_default();
        let broken = line.wrap_boundaries().iter().filter_map(|boundary| {
            let run = line.runs().get(boundary.run_ix)?;
            Some(run.glyphs.get(boundary.glyph_ix)?.index)
        });
        let starts = std::iter::once(0).chain(broken).collect();
        Self {
            line,
            starts,
            height,
            most: wrap,
        }
    }

    pub(super) fn height(&self) -> Pixels {
        self.height
    }

    #[cfg(test)]
    pub(super) fn text(&self) -> SharedString {
        self.line.text.clone()
    }

    pub(super) fn count(&self) -> usize {
        self.starts.len()
    }

    pub(super) fn width(&self) -> Pixels {
        self.line.unwrapped_layout.width
    }

    fn row(&self, index: usize) -> usize {
        self.starts.iter().rposition(|start| *start <= index).unwrap_or(0)
    }

    fn span(&self, row: usize) -> (usize, usize) {
        let end = self.starts.get(row + 1).copied().unwrap_or(self.line.len());
        (self.starts[row], end)
    }

    fn along(&self, row: usize, index: usize) -> Pixels {
        let layout = &self.line.unwrapped_layout;
        layout.x_for_index(index) - layout.x_for_index(self.starts[row])
    }

    pub(super) fn position(&self, index: usize) -> Point<Pixels> {
        let row = self.row(index);
        point(self.along(row, index), self.height * row as f32)
    }

    pub(super) fn shown(&self, index: usize, scroll: Point<Pixels>) -> Point<Pixels> {
        let at = self.position(index) - scroll;
        point(self.most.map_or(at.x, |most| at.x.min(most)), at.y)
    }

    pub(super) fn closest(&self, position: Point<Pixels>) -> usize {
        let row = (position.y.max(px(0.)) / self.height).floor() as usize;
        let row = row.min(self.count() - 1);
        let (start, end) = self.span(row);
        let from = self.line.unwrapped_layout.x_for_index(start);
        let index = self
            .line
            .unwrapped_layout
            .closest_index_for_x(position.x.max(px(0.)) + from);
        let last = if row + 1 == self.count() {
            end
        } else {
            let drawn = &self.line.text[start..end];
            start + drawn.char_indices().next_back().map_or(0, |(at, _)| at)
        };
        index.clamp(start, last)
    }

    pub(super) fn under(&self, position: Point<Pixels>) -> Option<usize> {
        self.line.index_for_position(position, self.height).ok()
    }

    pub(super) fn beside(&self, index: usize, down: bool) -> usize {
        let at = self.position(index);
        match (self.row(index), down) {
            (0, false) => 0,
            (row, true) if row + 1 == self.count() => self.line.len(),
            (_, true) => self.closest(point(at.x, at.y + self.height)),
            (_, false) => self.closest(point(at.x, at.y - self.height)),
        }
    }

    pub(super) fn covered(&self, from: usize, to: usize) -> impl Iterator<Item = (Pixels, Pixels, Pixels)> {
        (self.row(from)..=self.row(to)).filter_map(move |row| {
            let (start, end) = self.span(row);
            let (left, right) = (self.along(row, from.max(start)), self.along(row, to.min(end)));
            (right > left).then_some((self.height * row as f32, left, right))
        })
    }

    pub(super) fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut gpui::App) {
        let _ = self.line.paint(origin, self.height, TextAlign::Left, None, window, cx);
    }
}

pub(super) fn hint(text: SharedString, font: Font, size: Pixels, width: Pixels, window: &Window) -> SharedString {
    let mut wrapper = window.text_system().line_wrapper(font, size);
    wrapper.truncate_line(text, width, "…", &[], TruncateFrom::End).0
}
