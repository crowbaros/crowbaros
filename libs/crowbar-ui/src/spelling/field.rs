// SPDX-License-Identifier: MIT

use super::{Dictionary, EditMenu, Editing, MenuHost, Word, WordAt};
use crate::{TextBuffer, UiPalette};
use crowbar_spelling::{Check, IgnoredWords, prose::Prose};
use gpui::{Context, FocusHandle, Hsla, Pixels, Point, Subscription, Task, TextRun, UnderlineStyle, Window, px, rgb};
use std::{ops::Range, sync::Arc};

/// An opt-in writing field with a bounded text buffer.
pub trait WritingField: MenuHost {
    fn writing(&mut self) -> Option<(&mut Writing, &mut TextBuffer)>;
}

/// A keystroke leaves the active word open. Other sources provide finished prose.
#[derive(Clone, Copy)]
pub enum Input {
    Typing,
    Finished,
}

struct Correction {
    start: usize,
    before: String,
    after: String,
    selection: Range<usize>,
    reversed: bool,
}

/// Spelling and edit-menu state for a short text control. A default field checks nothing.
#[derive(Default)]
pub struct Writing {
    pub menu: Option<EditMenu>,
    format: Option<fn(&str) -> Option<Prose>>,
    ignored: IgnoredWords,
    marks: Vec<Range<usize>>,
    text: Option<Arc<str>>,
    blur: Option<Subscription>,
    settings: Option<Subscription>,
    active: Option<usize>,
    scan: Option<Task<()>>,
    undo: Vec<Correction>,
    redo: Vec<Correction>,
}

impl Writing {
    /// Select the lifetime of Ignore even if the new draft contains identical text.
    pub fn enable<T: WritingField>(
        &mut self,
        buffer: &TextBuffer,
        format: fn(&str) -> Option<Prose>,
        ignored: IgnoredWords,
        cx: &mut Context<T>,
    ) {
        if buffer.is_sensitive() || self.format.is_some() && self.ignored.same_scope(&ignored) {
            return;
        }
        if self.settings.is_none() {
            self.settings = Some(cx.observe_global::<super::Settings>(|host: &mut T, cx| {
                let Some((writing, buffer)) = host.writing() else {
                    return;
                };
                writing.refresh(buffer, cx);
                cx.notify();
            }));
        }
        self.format = Some(format);
        self.ignored = ignored;
        self.changed(buffer, Input::Finished, cx);
        cx.notify();
    }

    /// Stop offering choices for a field as soon as the person leaves it.
    pub fn track_focus<T: WritingField>(&mut self, focus: &FocusHandle, window: &mut Window, cx: &mut Context<T>) {
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(focus, window, |host: &mut T, _, cx| {
                let Some((writing, _)) = host.writing() else { return };
                writing.moved();
                cx.notify();
            }));
        }
    }

    pub fn changed<T: WritingField>(&mut self, buffer: &TextBuffer, input: Input, cx: &mut Context<T>) {
        self.undo.clear();
        self.redo.clear();
        self.active = matches!(input, Input::Typing).then(|| buffer.cursor_offset());
        self.scan(buffer, self.active.is_some(), cx);
    }

    pub fn moved(&mut self) {
        self.active = None;
        self.menu = None;
    }

    fn prose(&self, buffer: &TextBuffer) -> Option<Prose> {
        if buffer.is_sensitive() || buffer.is_composing() || buffer.is_empty() {
            return None;
        }
        self.format?(buffer.text())
    }

    pub fn refresh<T: WritingField>(&mut self, buffer: &TextBuffer, cx: &mut Context<T>) {
        self.scan(buffer, false, cx);
    }

    fn scan<T: WritingField>(&mut self, buffer: &TextBuffer, typing: bool, cx: &mut Context<T>) {
        self.menu = None;
        self.scan = None;
        if let Some(previous) = self.text.take()
            && typing
            && self.prose(buffer).is_some()
            && Dictionary::current(cx).is_some()
        {
            let end = previous
                .bytes()
                .zip(buffer.text().bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let prefix = &previous[..previous.floor_char_boundary(end)];
            let finished = prefix.rfind(char::is_whitespace).unwrap_or(0);
            self.marks.retain(|range| range.end <= finished);
        } else {
            self.marks.clear();
        }
        let Some(format) = self.prose(buffer) else { return };
        let Some(dictionary) = Dictionary::current(cx) else {
            return;
        };
        let ignored = self.ignored.clone();
        let text = Arc::<str>::from(buffer.text());
        self.text = Some(text.clone());
        let check = dictionary.clone();
        let task = cx.background_executor().spawn(async move {
            let checker = check.checker().ok()?;
            let mut marks = Vec::new();
            for range in format.words(&text, &[]) {
                if !check.is_current() {
                    return None;
                }
                let word = &text[range.clone()];
                if checker.check(word) == Check::Misspelled && !ignored.contains(word) {
                    marks.push(range);
                }
            }
            Some((text, ignored, marks))
        });
        self.scan = Some(cx.spawn(async move |this, cx| {
            let Some((text, ignored, marks)) = task.await else {
                return;
            };
            let _ = this.update(cx, |host, cx| {
                let Some((writing, current)) = host.writing() else {
                    return;
                };
                if dictionary.is_current()
                    && writing.ignored.same_scope(&ignored)
                    && !current.is_sensitive()
                    && !current.is_composing()
                    && text.as_ref() == current.text()
                {
                    writing.marks = marks;
                    cx.notify();
                }
            });
        }));
    }

    pub fn open<T: WritingField>(
        &mut self,
        buffer: &TextBuffer,
        location: Option<WordAt>,
        anchor: Point<Pixels>,
        can_paste: bool,
        cx: &mut Context<T>,
    ) {
        let mut menu = EditMenu::new(anchor, Editing::for_buffer(buffer, can_paste), cx);
        if let Some(at) = location
            && let Some(format) = self.prose(buffer)
            && Dictionary::current(cx).is_some()
        {
            let text = buffer.text().to_owned();
            menu.lookup(
                self.ignored.clone(),
                buffer.max_len().saturating_sub(text.len()),
                move || {
                    let range = format.words(&text, &[]).into_iter().find(|r| at.matches(r))?;
                    Some(Word {
                        text: text[range.clone()].to_owned(),
                        range,
                    })
                },
                cx,
            );
        }
        self.menu = Some(menu);
        cx.notify();
    }

    pub fn correct<T: WritingField>(
        &mut self,
        buffer: &mut TextBuffer,
        target: Word,
        replacement: String,
        cx: &mut Context<T>,
    ) -> bool {
        let edit = Correction {
            start: target.range.start,
            before: target.text,
            after: replacement,
            selection: buffer.selected_range(),
            reversed: buffer.selection_reversed(),
        };
        if self.format.is_none() || !edit.apply(buffer, true) {
            return false;
        }
        self.undo.push(edit);
        self.redo.clear();
        self.active = None;
        self.refresh(buffer, cx);
        true
    }

    pub fn undo<T: WritingField>(&mut self, buffer: &mut TextBuffer, redo: bool, cx: &mut Context<T>) -> bool {
        let (source, dest) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(edit) = source.pop() else { return false };
        if !edit.apply(buffer, redo) {
            return false;
        }
        dest.push(edit);
        self.active = None;
        self.refresh(buffer, cx);
        true
    }

    #[cfg(feature = "test-support")]
    pub fn scan_pending_for_tests(&self) -> bool {
        self.scan.as_ref().is_some_and(|task| !task.is_ready())
    }

    pub fn marks(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.marks
            .iter()
            .filter(|r| !self.active.is_some_and(|at| r.start <= at && at <= r.end))
            .cloned()
    }

    pub fn description(&self, buffer: &TextBuffer) -> Option<String> {
        if buffer.is_sensitive() || buffer.is_composing() {
            return None;
        }
        let words = self
            .marks()
            .filter_map(|r| buffer.text().get(r))
            .take(5)
            .collect::<Vec<_>>();
        (!words.is_empty()).then(|| {
            format!(
                "Check spelling of {}. Press Shift+F10 for corrections.",
                words.join(", ")
            )
        })
    }

    pub fn runs(&self, run: TextRun, palette: UiPalette) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let wave = underline(palette);
        let mut start = 0;
        for range in self.marks() {
            if range.start < start || range.end > run.len {
                continue;
            }
            if start < range.start {
                runs.push(TextRun {
                    len: range.start - start,
                    ..run.clone()
                });
            }
            runs.push(TextRun {
                len: range.len(),
                underline: Some(wave),
                ..run.clone()
            });
            start = range.end;
        }
        if start < run.len || runs.is_empty() {
            runs.push(TextRun {
                len: run.len - start,
                ..run
            });
        }
        runs
    }
}

impl Correction {
    fn apply(&self, buffer: &mut TextBuffer, forward: bool) -> bool {
        let (old, new) = if forward {
            (&self.before, &self.after)
        } else {
            (&self.after, &self.before)
        };
        let range = self.start..self.start.saturating_add(old.len());
        if buffer.is_sensitive()
            || buffer.is_composing()
            || buffer.text().get(range.clone()) != Some(old)
            || buffer.text().len() - old.len() + new.len() > buffer.max_len()
        {
            return false;
        }
        if !buffer.replace_text_in_range(Some(buffer.range_to_utf16(&range)), new) {
            return false;
        }
        if !forward {
            let (from, to) = if self.reversed {
                (self.selection.end, self.selection.start)
            } else {
                (self.selection.start, self.selection.end)
            };
            buffer.move_to(from);
            buffer.select_to(to);
        }
        true
    }
}

/// Use a single-pixel wave with enough contrast on the active writing surface.
pub fn underline(palette: UiPalette) -> UnderlineStyle {
    let color: Hsla = rgb(mark_color(palette)).into();
    UnderlineStyle {
        color: Some(color),
        thickness: px(1.),
        wavy: true,
    }
}

fn mark_color(palette: UiPalette) -> u32 {
    let contrast = |ink| {
        [palette.canvas, palette.surface, palette.surface_elevated]
            .into_iter()
            .map(|surface| crowbar_theme::contrast_ratio(ink, surface))
            .fold(f64::INFINITY, f64::min)
    };
    let themed = palette.danger;
    let red = themed >> 16;
    if red > ((themed >> 8) & 255).max(themed & 255) + 20 && contrast(themed) >= 3. {
        return themed;
    }
    let fallback = if palette.is_dark { 0xff7979 } else { 0xb82032 };
    if contrast(fallback) >= 3. {
        fallback
    } else if contrast(0xffcdcd) > contrast(0x61000a) {
        0xffcdcd
    } else {
        0x61000a
    }
}

#[cfg(test)]
mod tests {
    use super::{UiPalette, mark_color};
    use crowbar_theme::{builtin, contrast_ratio};

    #[test]
    fn spelling_waves_stay_red_and_legible_in_light_dark_and_monochrome_themes() {
        for theme in builtin::builtin_themes() {
            let mut palette = UiPalette::from_theme(&theme);
            for danger in [palette.danger, palette.surface] {
                palette.danger = danger;
                let ink = mark_color(palette);
                assert!((ink >> 16) > ((ink >> 8) & 255).max(ink & 255));
                for surface in [palette.canvas, palette.surface, palette.surface_elevated] {
                    assert!(contrast_ratio(ink, surface) >= 3., "{}", theme.id);
                }
            }
        }
    }
}
