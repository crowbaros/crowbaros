// Adapted from GPUI 0.2.2 examples/input.rs; Copyright Zed Industries, Apache-2.0.
//! The message box of the Agent's surface: text of many lines, wrapped to
//! its width. It grows with what it holds, up to a limit, and then scrolls.
//!
//! Core UTF-8/UTF-16 offsets, grapheme boundaries, selection, IME composition,
//! and bounded multiline edits live in `crowbar_ui::TextBuffer`; this module
//! owns the wrapped-line layout (`Laid`/`Row`), 2D vertical caret movement,
//! auto-growing vertical scroll, and menu/rail key propagation.
//!
//! Enter is not the box's: whoever holds it decides what Enter does.
//! Shift+Enter begins a new line, continuing or exiting Markdown lists and
//! preserving indentation inside fenced code blocks. Tab and Shift+Tab indent
//! and outdent list items when no list menu or suggestion is active, and
//! otherwise move focus as usual. Typing a backtick wraps a selection or pairs
//! inline code outside fenced blocks, and live Markdown styling composes with
//! spelling waves and IME underlines while skipping drawer slash commands.
//! While a list is open above the box (`list_open`), Up, Down, Tab, Shift+Tab,
//! and Escape pass through to whoever holds it, and Left and Right too while
//! the list has a rail (`rail_open`).

use crate::agent::controller::PasteFailure;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use crowbar_spelling::{IgnoredWords, prose::Prose};
use crowbar_ui::{
    TextBuffer,
    spelling::{EditAction, EditMenu, Input, MenuHost, WordAt, Writing, WritingField, menu_keys},
};
use gpui::{prelude::*, *};

mod markdown_edit;
mod markdown_style;
mod paste;
pub(crate) use paste::PastePoint;

actions!(
    composer,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        Newline,
        Paste,
        Cut,
        Copy,
        Take,
        Outdent,
        Dismiss,
        OpenEditing,
        UndoCorrection,
        RedoCorrection,
    ]
);

/// The size of the box's text, and the height of each of its lines.
const TEXT_SIZE: f32 = 14.;
const LINE_HEIGHT: f32 = 22.;
const BOX_INSET: f32 = 6.;
/// The most lines the box grows to before it scrolls.
pub(crate) const MAX_LINES: usize = 8;

fn line_height(p: crate::theme::Palette) -> Pixels {
    p.interface.line(LINE_HEIGHT)
}

/// The height of a box that holds `lines` lines at the person's text size.
pub(crate) fn box_height(lines: usize, p: crate::theme::Palette) -> Pixels {
    line_height(p) * lines as f32 + px(BOX_INSET)
}

/// The tallest box of whole lines that fits in `available`, at the person's text size.
pub(crate) fn whole_line_height(available: f32, p: crate::theme::Palette) -> f32 {
    let line = f32::from(line_height(p));
    let one = f32::from(box_height(1, p));
    let more = ((available - one) / line).floor();
    one + more.clamp(0., (MAX_LINES - 1) as f32) * line
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ComposerEvent {
    AcceptSuggestion(String),
    PasteRequested,
}

impl EventEmitter<ComposerEvent> for Composer {}

fn clipboard_has_pasteable_content(accepts_attachments: bool, cx: &App) -> bool {
    if let Some(offered) = cx.clipboard_mime_types() {
        let refs: Vec<&str> = offered.iter().map(String::as_str).collect();
        return if accepts_attachments {
            matches!(
                crate::composer_attachments::select_paste_mime(&refs),
                Some((_, kind)) if !matches!(kind, crate::composer_attachments::ClipboardOfferKind::UnsupportedImage)
            )
        } else {
            crate::composer_attachments::select_text_mime(&refs).is_some()
        };
    }
    cx.read_from_clipboard().is_some_and(|item| {
        item.text().is_some_and(|t| !t.is_empty())
            || (accepts_attachments
                && item
                    .entries()
                    .iter()
                    .any(|entry| matches!(entry, ClipboardEntry::Image(_))))
    })
}

fn read_text_stream_bounded(reader: Box<dyn std::io::Read + Send>) -> Option<String> {
    use crate::composer_attachments::{MAX_CLIPBOARD_TEXT_BYTES, read_bounded};

    let bytes = read_bounded(reader, MAX_CLIPBOARD_TEXT_BYTES).ok()?;
    (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// Where the box's text was last laid out: each line the person typed, as
/// the rows it wrapped to.
#[derive(Default)]
struct Laid {
    lines: Vec<WrappedLine>,
    /// Where each typed line starts in the text.
    starts: Vec<usize>,
    bounds: Option<Bounds<Pixels>>,
}

/// A row of the laid out text: the typed line it is of, and the part of
/// that line it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    line: usize,
    start: usize,
    end: usize,
}

impl Laid {
    /// Where a typed line's rows begin within it.
    fn breaks(line: &WrappedLine) -> Vec<usize> {
        let mut breaks = vec![0];
        for boundary in line.wrap_boundaries() {
            if let Some(glyph) = line
                .unwrapped_layout
                .runs
                .get(boundary.run_ix)
                .and_then(|run| run.glyphs.get(boundary.glyph_ix))
            {
                breaks.push(glyph.index);
            }
        }
        breaks
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (line, laid) in self.lines.iter().enumerate() {
            let breaks = Self::breaks(laid);
            for (at, start) in breaks.iter().enumerate() {
                let end = breaks.get(at + 1).copied().unwrap_or(laid.len());
                rows.push(Row {
                    line,
                    start: *start,
                    end,
                });
            }
        }
        rows
    }

    /// The row an offset in the text is on, and how far along it.
    fn place(&self, offset: usize) -> Option<(usize, Pixels)> {
        let rows = self.rows();
        let line = self.starts.iter().rposition(|start| *start <= offset)?;
        let local = (offset - self.starts[line]).min(self.lines.get(line)?.len());
        // An offset where a line wraps is at the start of the row after.
        let row = rows.iter().rposition(|row| row.line == line && row.start <= local)?;
        let layout = &self.lines[line].unwrapped_layout;
        Some((row, layout.x_for_index(local) - layout.x_for_index(rows[row].start)))
    }

    /// The offset in the text nearest a place on a row.
    fn offset(&self, row: usize, x: Pixels) -> usize {
        let rows = self.rows();
        let Some(row) = rows.get(row.min(rows.len().saturating_sub(1))) else {
            return 0;
        };
        let layout = &self.lines[row.line].unwrapped_layout;
        let local = layout
            .closest_index_for_x(x + layout.x_for_index(row.start))
            .clamp(row.start, row.end);
        self.starts[row.line] + local
    }
}

pub(crate) struct Composer {
    suggestion: Option<String>,
    pub(crate) palette: crate::theme::Palette,
    /// A list is open above the box, and takes Up, Down, Tab, and Escape.
    pub(crate) list_open: bool,
    /// The list has a rail beside it, which takes Left and Right.
    pub(crate) rail_open: bool,
    pub(crate) trap_tab: bool,
    /// When true, Paste emits [`ComposerEvent::PasteRequested`] so the surface handles files, images, and text.
    is_thread_input: bool,
    within: Option<ScrollHandle>,
    revealed: Cell<Option<(usize, usize, Pixels)>>,
    opened: Cell<bool>,
    label: &'static str,
    pastes: paste::Pastes,
    comment_session: Rc<()>,
    comment_paste_error: Option<PasteFailure>,
    comment_guard: Option<CommentGuard>,
    whole_paste: bool,
    focus_handle: FocusHandle,
    state: TextBuffer,
    laid: Laid,
    /// How many rows the text wrapped to, when it was last laid out.
    rows: usize,
    scroll_y: Pixels,
    /// True after mouse-wheel scrolling until the caret moves or text changes.
    manual_scroll: bool,
    /// Where Up and Down keep the caret, across rows of other lengths.
    goal_x: Option<Pixels>,
    is_selecting: bool,
    auto_closed_backtick_at: Option<usize>,
    writing: Writing,
}

struct CommentGuard {
    model: WeakEntity<crate::model::Model>,
    public: String,
    notice: Option<&'static str>,
}

impl Composer {
    pub(crate) fn new(placeholder: impl Into<String>, max_len: usize, cx: &mut Context<Self>) -> Self {
        Self {
            suggestion: None,
            palette: crate::theme::Palette::default(),
            list_open: false,
            rail_open: false,
            trap_tab: false,
            is_thread_input: false,
            within: None,
            revealed: Cell::default(),
            opened: Cell::default(),
            label: "Quote comment",
            pastes: paste::Pastes::default(),
            comment_session: Rc::default(),
            comment_paste_error: None,
            comment_guard: None,
            whole_paste: false,
            focus_handle: cx.focus_handle(),
            state: TextBuffer::new_multiline(placeholder, max_len),
            laid: Laid::default(),
            rows: 1,
            scroll_y: px(0.),
            manual_scroll: false,
            goal_x: None,
            is_selecting: false,
            auto_closed_backtick_at: None,
            writing: Writing::default(),
        }
    }

    pub(crate) fn for_thread(placeholder: impl Into<String>, max_len: usize, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(placeholder, max_len, cx);
        input.focus_handle = input.focus_handle.tab_stop(true);
        input.is_thread_input = true;
        input.label = "Message or custom answer";
        input
    }

    pub(crate) fn for_note(
        label: &'static str,
        placeholder: &str,
        max_len: usize,
        within: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = Self::new(placeholder, max_len, cx);
        input.focus_handle = input.focus_handle.tab_stop(true);
        input.label = label;
        input.within = Some(within);
        input
    }

    pub(crate) fn check_spelling(&mut self, ignored: IgnoredWords, cx: &mut Context<Self>) {
        self.writing.enable(
            &self.state,
            |text| (!crate::agent::slash::is_drawer_command(text)).then_some(Prose::Drawer),
            ignored,
            cx,
        );
    }

    pub(crate) fn begin_quote_comment(
        &mut self,
        text: String,
        model: &Entity<crate::model::Model>,
        cx: &mut Context<Self>,
    ) {
        self.begin_comment(text, cx);
        self.comment_guard = Some(CommentGuard {
            model: model.downgrade(),
            public: self.state.text().to_owned(),
            notice: None,
        });
    }

    pub(crate) fn begin_comment(&mut self, text: String, cx: &mut Context<Self>) {
        self.comment_guard = None;
        self.comment_session = Rc::default();
        self.writing = Writing::default();
        self.state.set_text(text);
        self.scroll_y = px(0.);
        self.after_edit(cx);
        self.writing
            .enable(&self.state, |_| Some(Prose::Markdown), IgnoredWords::default(), cx);
    }

    pub(crate) fn begin_note(&mut self, text: String, cx: &mut Context<Self>) {
        self.begin_comment(text, cx);
        self.opened.set(true);
    }

    pub(crate) fn resume_note(&mut self, text: String, failure: Option<PasteFailure>, cx: &mut Context<Self>) {
        self.begin_note(text, cx);
        self.comment_paste_error = failure;
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.state.is_composing()
    }

    fn reveal_caret(&self, rows: usize, caret: Bounds<Pixels>, window: &Window) {
        let Some(scroll) = &self.within else { return };
        if !self.focus_handle.is_focused(window) {
            self.revealed.set(None);
            return;
        }
        let clip = scroll.bounds();
        let now = Some((self.state.cursor_offset(), rows, clip.size.height));
        if self.revealed.replace(now) == now || self.opened.replace(false) {
            return;
        }
        let margin = px(8.);
        let up = (clip.top() + margin - caret.top()).max(px(0.));
        let down = (caret.bottom() + margin - clip.bottom()).max(px(0.));
        let old = scroll.offset().y;
        let y = (old + if up > px(0.) { up } else { -down }).clamp(-scroll.max_offset().y.max(down - old), px(0.));
        if y != old {
            scroll.set_offset(point(px(0.), y));
            window.request_animation_frame();
        }
    }

    pub(crate) fn take_comment(&mut self, cx: &mut Context<Self>) -> String {
        self.comment_session = Rc::default();
        self.comment_paste_error = None;
        self.comment_guard = None;
        self.writing = Writing::default();
        cx.notify();
        self.state.take_text()
    }

    fn edited(&mut self, source: Input, cx: &mut Context<Self>) {
        self.after_edit(cx);
        self.writing.changed(&self.state, source, cx);
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(guard) = &mut self.comment_guard {
            if let Some(model) = guard.model.upgrade()
                && let Some(public) = model.read(cx).agent.undo_private_edit(&guard.public, self.state.text())
            {
                guard.public = public;
                self.state.set_text(&guard.public);
                guard.notice = Some("Keep the secret out of the comment.");
            } else {
                guard.notice = None;
                self.state.text().clone_into(&mut guard.public);
            }
        }
        self.comment_paste_error = None;
        self.goal_x = None;
        self.manual_scroll = false;
        self.auto_closed_backtick_at = None;
        cx.notify();
    }

    pub(crate) fn require_whole_paste(&mut self) {
        self.whole_paste = true;
    }

    pub(crate) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.whole_paste || self.comment_guard.is_some() {
            let point = self.paste_point();
            self.comment_paste_error = None;
            if !self.paste_at(point, text, cx) {
                self.comment_paste_error.get_or_insert(PasteFailure::Incomplete);
                cx.notify();
            }
        } else if self.state.paste_text(text) {
            self.edited(Input::Finished, cx);
        }
    }

    pub(crate) fn paste_point(&mut self) -> PastePoint {
        self.pastes.begin(&self.state)
    }

    pub(crate) fn preview_paste(
        &self,
        point: &PastePoint,
        text: &str,
    ) -> Option<(crowbar_protocol::lever::SecretValue, Range<usize>)> {
        point.preview(&self.state, text)
    }

    pub(crate) fn paste_whole_at(&mut self, point: PastePoint, text: &str, cx: &mut Context<Self>) -> bool {
        !point.exceeds_limit(&self.state, text) && self.paste_at(point, text, cx)
    }

    pub(crate) fn paste_at(&mut self, point: PastePoint, text: &str, cx: &mut Context<Self>) -> bool {
        if let Some(guard) = &mut self.comment_guard {
            let Some((result, _)) = point.preview(&self.state, text) else {
                return false;
            };
            if crate::agent::private_paste::contains_key(text)
                || crate::agent::private_paste::contains_key(result.as_str())
            {
                guard.notice = Some("This looks like a key. Paste it in the message to choose.");
                return false;
            }
            if let Some(model) = guard.model.upgrade()
                && model.read(cx).agent.check_public_text(result.as_str()).is_err()
            {
                guard.notice = Some("Keep the secret out of the comment.");
                return false;
            }
        }
        if self.whole_paste && point.exceeds_limit(&self.state, text) {
            self.comment_paste_error = Some(PasteFailure::TooLong);
            return false;
        }
        if !self.pastes.insert(point, &mut self.state, text) {
            return false;
        }
        self.edited(Input::Finished, cx);
        true
    }

    pub(crate) fn has_context_menu(&self) -> bool {
        self.writing.menu.is_some()
    }

    pub(crate) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.writing.menu.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn text(&self) -> String {
        self.state.text().to_string()
    }

    pub(crate) fn cursor_offset(&self) -> usize {
        self.state.cursor_offset()
    }

    pub(crate) fn selection(&self) -> (usize, usize) {
        let range = self.state.selected_range();
        if self.state.selection_reversed() {
            (range.end, range.start)
        } else {
            (range.start, range.end)
        }
    }

    pub(crate) fn restore_selection(&mut self, (anchor, head): (usize, usize), cx: &mut Context<Self>) {
        self.move_to(anchor, cx);
        self.select_to(head, cx);
    }

    /// Puts `text` in the box, with the caret after it.
    pub(crate) fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.state.text() == text {
            return;
        }
        self.state.set_text(text);
        self.scroll_y = px(0.);
        self.edited(Input::Finished, cx);
    }

    /// Updates the placeholder text displayed when the box is empty.
    pub(crate) fn set_placeholder(&mut self, placeholder: impl Into<String>, cx: &mut Context<Self>) {
        let placeholder = placeholder.into();
        if self.state.placeholder() == placeholder {
            return;
        }
        self.state.set_placeholder(placeholder);
        cx.notify();
    }

    pub(crate) fn set_suggestion(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        if self.suggestion != text {
            self.suggestion = text;
            cx.notify();
        }
    }

    fn offered_suggestion(&self) -> Option<&str> {
        self.suggestion.as_deref().filter(|_| {
            self.state.is_empty()
                && self.state.marked_range().is_none()
                && !self.list_open
                && self.writing.menu.is_none()
        })
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.state.move_to(offset);
        self.writing.moved();
        self.manual_scroll = false;
        self.auto_closed_backtick_at = None;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.state.select_to(offset);
        self.writing.moved();
        self.manual_scroll = false;
        self.auto_closed_backtick_at = None;
        cx.notify();
    }

    /// The offset a row up or down from the caret, keeping to the place
    /// along the row the caret set out from.
    fn vertical(&mut self, down: bool) -> usize {
        let cursor = self.state.cursor_offset();
        let Some((row, x)) = self.laid.place(cursor) else {
            return cursor;
        };
        let x = *self.goal_x.get_or_insert(x);
        let rows = self.laid.rows().len();
        match (down, row) {
            (false, 0) => 0,
            (true, last) if last + 1 >= rows => self.state.text().len(),
            (false, _) => self.laid.offset(row - 1, x),
            (true, _) => self.laid.offset(row + 1, x),
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.rail_open {
            return cx.propagate();
        }
        self.goal_x = None;
        self.manual_scroll = false;
        self.auto_closed_backtick_at = None;
        self.state.left();
        self.writing.moved();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.rail_open {
            return cx.propagate();
        }
        self.goal_x = None;
        self.manual_scroll = false;
        self.auto_closed_backtick_at = None;
        self.state.right();
        self.writing.moved();
        cx.notify();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.list_open {
            return cx.propagate();
        }
        let to = self.vertical(false);
        self.move_to(to, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.list_open {
            return cx.propagate();
        }
        let to = self.vertical(true);
        self.move_to(to, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(false);
        self.select_to(to, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(true);
        self.select_to(to, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.manual_scroll = false;
        self.state.select_left();
        self.writing.moved();
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.manual_scroll = false;
        self.state.select_right();
        self.writing.moved();
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.manual_scroll = false;
        self.state.select_all();
        self.writing.moved();
        cx.notify();
    }

    /// The start and the end of the row the caret is on.
    fn row_ends(&self) -> (usize, usize) {
        let offset = self.state.cursor_offset();
        let Some((row, _)) = self.laid.place(offset) else {
            return (0, self.state.text().len());
        };
        let rows = self.laid.rows();
        let start = self.laid.starts[rows[row].line];
        (start + rows[row].start, start + rows[row].end)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.move_to(self.row_ends().0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.move_to(self.row_ends().1, cx);
    }

    fn apply_text_edit(&mut self, edit: markdown_edit::TextEdit, input: Input, cx: &mut Context<Self>) -> bool {
        if edit.range.is_empty() && edit.replacement.is_empty() {
            self.goal_x = None;
            self.move_to(edit.selection_after.start, cx);
            if !edit.selection_after.is_empty() {
                self.select_to(edit.selection_after.end, cx);
            }
            return true;
        }
        let new_len = self
            .state
            .text()
            .len()
            .saturating_sub(edit.range.len())
            .saturating_add(edit.replacement.len());
        if new_len > self.state.max_len() {
            return false;
        }
        let range_utf16 = self.state.range_to_utf16(&edit.range);
        if !self.state.replace_text_in_range(Some(range_utf16), &edit.replacement) {
            return false;
        }
        self.state.move_to(edit.selection_after.start);
        if !edit.selection_after.is_empty() {
            self.state.select_to(edit.selection_after.end);
        }
        self.edited(input, cx);
        true
    }

    pub(crate) fn continue_typing(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if key.key == "backspace" && key.modifiers == Modifiers::default() {
            self.backspace(&Backspace, window, cx);
        } else if key.modifiers.is_subset_of(&Modifiers::shift())
            && let Some(text) = key.key_char.as_deref()
            && !text.is_empty()
            && !text.chars().any(char::is_control)
        {
            self.replace_text_in_range(None, text, window, cx);
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.auto_closed_backtick_at == Some(self.state.cursor_offset())
            && !self.state.is_composing()
            && !crate::agent::slash::is_drawer_command(self.state.text())
            && let Some(edit) = markdown_edit::backspace_pair_edit(self.state.text(), self.state.selected_range())
            && self.apply_text_edit(edit, Input::Typing, cx)
        {
            return;
        }
        if self.state.backspace() {
            self.edited(Input::Typing, cx);
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.state.delete() {
            self.edited(Input::Typing, cx);
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        self.insert_newline(cx);
    }

    pub(crate) fn insert_newline(&mut self, cx: &mut Context<Self>) {
        if !self.state.is_composing()
            && !crate::agent::slash::is_drawer_command(self.state.text())
            && let Some(edit) = markdown_edit::shift_enter_edit(self.state.text(), self.state.selected_range())
            && self.apply_text_edit(edit, Input::Finished, cx)
        {
            return;
        }
        if self.state.insert_newline() {
            self.edited(Input::Typing, cx);
        }
    }

    fn take(&mut self, _: &Take, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_open {
            cx.propagate();
        } else if let Some(text) = self.offered_suggestion() {
            cx.emit(ComposerEvent::AcceptSuggestion(text.into()));
        } else if !self.state.is_composing()
            && !crate::agent::slash::is_drawer_command(self.state.text())
            && let Some(edit) = markdown_edit::list_indent_edit(self.state.text(), self.state.selected_range(), false)
            && self.apply_text_edit(edit, Input::Finished, cx)
        {
        } else if self.trap_tab {
            cx.propagate();
        } else {
            window.focus_next(cx);
        }
    }

    fn outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_open {
            cx.propagate();
            return;
        }
        if !self.state.is_composing()
            && self.offered_suggestion().is_none()
            && !crate::agent::slash::is_drawer_command(self.state.text())
            && let Some(edit) = markdown_edit::list_indent_edit(self.state.text(), self.state.selected_range(), true)
            && self.apply_text_edit(edit, Input::Finished, cx)
        {
            return;
        }
        if self.trap_tab || self.is_thread_input {
            cx.propagate();
        } else {
            window.focus_prev(cx);
        }
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.writing.menu.take().is_some() {
            cx.notify();
            return;
        }
        cx.propagate();
    }

    fn trigger_paste(&mut self, cx: &mut Context<Self>) {
        if self.is_thread_input {
            cx.emit(ComposerEvent::PasteRequested);
            return;
        }
        self.paste_offered_text(cx.clipboard_mime_types().as_deref(), cx);
    }

    fn paste_offered_text(&mut self, offered: Option<&[String]>, cx: &mut Context<Self>) {
        let text = if let Some(offered) = offered {
            let refs: Vec<&str> = offered.iter().map(String::as_str).collect();
            match crate::composer_attachments::select_text_mime(&refs).and_then(|mime| cx.open_clipboard_mime(mime)) {
                Some((true, reader)) => read_text_stream_bounded(reader),
                Some((false, reader)) => {
                    let read_task = cx
                        .background_executor()
                        .spawn(async move { read_text_stream_bounded(reader) });
                    self.receive_comment_paste(read_task, cx);
                    return;
                }
                None => None,
            }
        } else {
            cx.read_from_clipboard().and_then(|item| item.text())
        };
        if let Some(text) = text {
            self.paste_text(&text, cx);
        } else if self.whole_paste {
            self.comment_paste_error = Some(PasteFailure::Incomplete);
            cx.notify();
        }
    }

    pub(crate) fn pasting_comment(&self) -> bool {
        Rc::strong_count(&self.comment_session) > 1
    }

    pub(crate) fn comment_paste_status(&self) -> Option<&'static str> {
        if self.pasting_comment() {
            Some("Pasting text…")
        } else {
            self.comment_guard
                .as_ref()
                .and_then(|guard| guard.notice)
                .or_else(|| self.comment_paste_error.map(|_| "Paste failed. Try again."))
        }
    }

    pub(crate) fn unresolved_paste(&self) -> Option<PasteFailure> {
        self.comment_paste_error
            .or_else(|| self.pasting_comment().then_some(PasteFailure::Incomplete))
    }

    pub(crate) fn receive_comment_paste(&mut self, read: Task<Option<String>>, cx: &mut Context<Self>) {
        if !self.pasting_comment() {
            self.comment_paste_error = None;
        }
        let session = self.comment_session.clone();
        let point = self.paste_point();
        let read = read.with_timeout(std::time::Duration::from_secs(30), cx.background_executor());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let text = read.await.ok().flatten();
            let _ = this.update(cx, |composer, cx| {
                if Rc::ptr_eq(&session, &composer.comment_session) {
                    drop(session);
                    let earlier = composer.comment_paste_error;
                    let inserted = text.is_some_and(|text| composer.paste_at(point, &text, cx));
                    composer.comment_paste_error = earlier
                        .or(composer.comment_paste_error)
                        .or_else(|| (!inserted).then_some(PasteFailure::Incomplete));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.writing.menu.take().is_some() {
            cx.notify();
        }
        self.trigger_paste(cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.writing.menu.take().is_some() {
            cx.notify();
        }
        if let Some(text) = self.state.copy_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let closed = self.writing.menu.take().is_some();
        if let Some(text) = self.state.cut_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.edited(Input::Typing, cx);
        } else if closed {
            cx.notify();
        }
    }

    fn on_right_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus_handle, cx);
        let hit = self.character_at(event.position).map(WordAt::Character);
        self.open_at(hit, event.position, cx);
    }

    fn character_at(&self, point: Point<Pixels>) -> Option<usize> {
        let bounds = self.laid.bounds?;
        let local = bounds.localize(&point)?;
        let index = ((local.y + self.scroll_y) / line_height(self.palette)).floor() as usize;
        let row = *self.laid.rows().get(index)?;
        let layout = &self.laid.lines.get(row.line)?.unwrapped_layout;
        let byte = layout.index_for_x(local.x + layout.x_for_index(row.start))?;
        (byte < row.end).then_some(self.laid.starts[row.line] + byte)
    }

    fn open_at(&mut self, offset: Option<WordAt>, position: Point<Pixels>, cx: &mut Context<Self>) {
        let can_paste = clipboard_has_pasteable_content(self.is_thread_input, cx);
        self.writing.open(&self.state, offset, position, can_paste, cx);
    }

    fn open_editing(&mut self, _: &OpenEditing, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.state.cursor_offset();
        let Some(bounds) = self.laid.bounds else { return };
        let (row, x) = self.laid.place(offset).unwrap_or_default();
        let y = bounds.top() + line_height(self.palette) * (row + 1) as f32 - self.scroll_y;
        self.open_at(
            Some(WordAt::Caret(offset)),
            point(bounds.left() + x, y.clamp(bounds.top(), bounds.bottom())),
            cx,
        );
    }

    fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.writing.undo(&mut self.state, redo, cx) {
            self.after_edit(cx);
        } else {
            cx.propagate();
        }
    }

    pub(crate) fn context_menu_overlay(entity: &Entity<Self>, window: &Window, cx: &App) -> Option<Deferred> {
        let state = entity.read(cx);
        Some(state.writing.menu.as_ref()?.overlay(entity, state.palette.ui, window))
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.state.is_empty() {
            return 0;
        }
        let Some(bounds) = self.laid.bounds else {
            return 0;
        };
        let y = (position.y - bounds.top() + self.scroll_y).max(px(0.));
        let row = (y / line_height(self.palette)).floor() as usize;
        self.laid.offset(row, (position.x - bounds.left()).max(px(0.)))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.press(event, cx);
    }

    pub(crate) fn press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.writing.menu = None;
        self.is_selecting = true;
        self.goal_x = None;
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn line_limit(&self, window: &Window) -> usize {
        if self.within.is_some() {
            usize::MAX
        } else if self.is_thread_input {
            (window.viewport_size().height / self.palette.grow(110.)).clamp(2., MAX_LINES as f32) as usize
        } else {
            MAX_LINES
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(bounds) = self.laid.bounds else {
            return;
        };
        let line_height = line_height(self.palette);
        let delta = event.delta.pixel_delta(line_height).y;
        let max_scroll = line_height * self.rows as f32 - bounds.size.height;
        if max_scroll <= px(0.) {
            return;
        }
        let next = (self.scroll_y - delta).clamp(px(0.), max_scroll);
        if next != self.scroll_y {
            self.scroll_y = next;
            self.manual_scroll = true;
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }
}

impl MenuHost for Composer {
    fn edit_menu(&mut self) -> Option<&mut EditMenu> {
        self.writing.menu.as_mut()
    }

    fn dismiss_edit_menu(&mut self) {
        self.writing.menu = None;
    }

    fn apply_edit(&mut self, action: EditAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            EditAction::Replace(word, text) => {
                if self.writing.correct(&mut self.state, word, text, cx) {
                    self.after_edit(cx);
                }
            }
            EditAction::Ignore => self.writing.refresh(&self.state, cx),
            EditAction::Cut => self.cut(&Cut, window, cx),
            EditAction::Copy => self.copy(&Copy, window, cx),
            EditAction::Paste => self.paste(&Paste, window, cx),
            EditAction::SelectAll => self.select_all(&SelectAll, window, cx),
        }
    }
}

impl WritingField for Composer {
    fn writing(&mut self) -> Option<(&mut Writing, &mut TextBuffer)> {
        Some((&mut self.writing, &mut self.state))
    }
}

impl EntityInputHandler for Composer {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        crowbar_ui::text_input::ime::text_for_range(&self.state, &range_utf16, actual_range)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        crowbar_ui::text_input::ime::selected_text_range(&self.state)
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        crowbar_ui::text_input::ime::marked_text_range(&self.state)
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.state.unmark_text();
        self.edited(Input::Finished, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range_utf16.is_none()
            && new_text == "`"
            && !self.state.is_composing()
            && !crate::agent::slash::is_drawer_command(self.state.text())
            && let Some(outcome) = markdown_edit::backtick_edit(self.state.text(), self.state.selected_range())
            && self.apply_text_edit(outcome.edit, Input::Typing, cx)
        {
            if outcome.auto_closed {
                self.auto_closed_backtick_at = Some(self.state.cursor_offset());
            }
            return;
        }
        if self.state.replace_text_in_range(range_utf16, new_text) {
            self.edited(
                if new_text.chars().nth(1).is_some() {
                    Input::Finished
                } else {
                    Input::Typing
                },
                cx,
            );
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .replace_and_mark_text_in_range(range_utf16, new_text, new_selected_range_utf16)
        {
            self.edited(Input::Typing, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.state.range_from_utf16(&range_utf16);
        let (row, x) = self.laid.place(range.start)?;
        let line_height = line_height(self.palette);
        let top = bounds.top() + line_height * row as f32 - self.scroll_y;
        Some(Bounds::from_corners(
            point(bounds.left() + x, top),
            point(bounds.left() + x, top + line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.laid.bounds?;
        bounds.localize(&point)?;
        Some(self.state.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}

struct ComposerElement {
    input: Entity<Composer>,
}

struct ComposerText {
    text: SharedString,
    font_size: Pixels,
    inset: Pixels,
    trailing: Pixels,
    runs: Vec<TextRun>,
    fenced_blocks: Vec<Range<usize>>,
    wrap: Option<Pixels>,
    lines: Vec<WrappedLine>,
}

impl ComposerText {
    fn new(input: &Composer, window: &Window) -> Self {
        let is_empty = input.state.is_empty();
        let style = window.text_style();
        let (display_text, text_color): (SharedString, Hsla) = if is_empty {
            (
                input
                    .offered_suggestion()
                    .unwrap_or_else(|| input.state.placeholder())
                    .to_owned()
                    .into(),
                rgb(input.palette.muted).into(),
            )
        } else {
            (input.state.text().to_string().into(), style.color)
        };
        let marked = input.state.marked_range().filter(|_| !is_empty);
        let spell_marks: Vec<Range<usize>> = if is_empty || marked.is_some() {
            Vec::new()
        } else {
            input.writing.marks().collect()
        };
        let skip_markdown = is_empty || crate::agent::slash::is_drawer_command(&display_text);
        let styled = markdown_style::build_styled_composer(
            &display_text,
            crate::theme::literal_font(input.palette.interface),
            text_color,
            input.palette,
            marked,
            &spell_marks,
            skip_markdown,
        );
        Self {
            text: display_text,
            font_size: input.palette.interface.px(TEXT_SIZE),
            inset: px(if is_empty { 4. } else { 0. }),
            trailing: px(if input.is_thread_input && !is_empty { 7. } else { 2. }),
            runs: styled.runs,
            fenced_blocks: styled.fenced_blocks,
            wrap: None,
            lines: Vec::new(),
        }
    }

    fn lines(&mut self, width: Option<Pixels>, window: &Window) -> &mut Vec<WrappedLine> {
        let wrap = width.map(|width| (width - self.inset - self.trailing).max(px(20.)));
        if self.lines.is_empty() || self.wrap != wrap {
            self.wrap = wrap;
            self.lines = window
                .text_system()
                .shape_text(self.text.clone(), self.font_size, &self.runs, wrap, None)
                .unwrap_or_default()
                .into_vec();
        }
        &mut self.lines
    }
}

struct PrepaintState {
    lines: Vec<WrappedLine>,
    starts: Vec<usize>,
    rows: usize,
    scroll_y: Pixels,
    cursor: Option<PaintQuad>,
    code_blocks: Vec<PaintQuad>,
    selection: Vec<PaintQuad>,
}

impl Element for ComposerElement {
    type RequestLayoutState = Rc<RefCell<ComposerText>>;
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let limit = input.line_limit(window);
        let line_height = line_height(input.palette);
        let text = Rc::new(RefCell::new(ComposerText::new(input, window)));
        let measure = text.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.height = px(0.).into();
        style.flex_grow = 1.;
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let mut text = measure.borrow_mut();
            let padding = text.inset + text.trailing;
            let lines = text.lines(width, window);
            let rows = lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum::<usize>();
            let width = width
                .unwrap_or_else(|| lines.iter().map(|line| line.width()).max().unwrap_or_default().ceil() + padding);
            size(width, line_height * rows.clamp(1, limit) as f32)
        });
        (layout, text)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        text: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let is_empty = input.state.is_empty();
        let selected_range = input.state.selected_range();
        let cursor = input.state.cursor_offset();
        let line_height = line_height(input.palette);

        let (lines, fenced_blocks) = {
            let mut text_ref = text.borrow_mut();
            let lines = std::mem::take(text_ref.lines(Some(bounds.size.width), window));
            let fenced_blocks = std::mem::take(&mut text_ref.fenced_blocks);
            (lines, fenced_blocks)
        };
        let mut starts = Vec::with_capacity(lines.len());
        let mut line_rows = Vec::with_capacity(lines.len());
        let mut at = 0;
        let mut row_at = 0;
        for line in &lines {
            starts.push(at);
            line_rows.push(row_at);
            at += line.len() + 1;
            row_at += line.wrap_boundaries().len() + 1;
        }
        let laid = Laid {
            lines,
            starts,
            bounds: Some(bounds),
        };
        let all_rows = laid.rows();
        let rows = all_rows.len().max(1);

        let (caret_row, caret_x) = if is_empty {
            (0, px(0.))
        } else {
            laid.place(cursor).unwrap_or((0, px(0.)))
        };
        let caret_top = line_height * caret_row as f32;
        let height = bounds.size.height;
        let max_scroll = (line_height * rows as f32 - height).max(px(0.));
        let place = point(bounds.left() + caret_x, bounds.top() + caret_top);
        input.reveal_caret(rows, Bounds::new(place, size(px(2.), line_height)), window);
        let scroll_y = if input.manual_scroll {
            input.scroll_y.clamp(px(0.), max_scroll)
        } else {
            input
                .scroll_y
                .min(caret_top)
                .max(caret_top + line_height - height)
                .min(max_scroll)
                .max(px(0.))
        };

        let mut code_blocks = Vec::with_capacity(fenced_blocks.len());
        if !fenced_blocks.is_empty() {
            let bg = markdown_style::fenced_block_fill(input.palette);
            let border = markdown_style::fenced_block_border(input.palette);
            for block in fenced_blocks {
                if block.is_empty() || block.start >= laid.lines.len() {
                    continue;
                }
                let end_line = (block.end - 1).min(laid.lines.len() - 1);
                let first_row = line_rows[block.start];
                let last_row_end = line_rows[end_line] + laid.lines[end_line].wrap_boundaries().len() + 1;
                let top = bounds.top() + line_height * first_row as f32 - scroll_y;
                let bottom = bounds.top() + line_height * last_row_end as f32 - scroll_y;
                if bottom <= bounds.top() || top >= bounds.bottom() {
                    continue;
                }
                code_blocks.push(PaintQuad {
                    bounds: Bounds::from_corners(point(bounds.left(), top), point(bounds.right(), bottom)),
                    corner_radii: Corners::all(px(4.)),
                    background: bg.into(),
                    border_widths: Edges {
                        top: px(1.),
                        right: px(0.),
                        bottom: px(1.),
                        left: px(0.),
                    },
                    border_color: border,
                    border_style: BorderStyle::Solid,
                });
            }
        }

        let mut selection = Vec::new();
        let mut caret = None;
        if selected_range.is_empty() || is_empty {
            caret = Some(fill(
                Bounds::new(
                    point(bounds.left() + caret_x, bounds.top() + caret_top - scroll_y),
                    size(px(2.), line_height),
                ),
                rgb(input.palette.focus),
            ));
        } else {
            let sel_bg = input.palette.to_ui_palette().selection_bg();
            for (at, row) in all_rows.iter().enumerate() {
                let start = laid.starts[row.line];
                let from = selected_range.start.max(start + row.start);
                let to = selected_range.end.min(start + row.end);
                let takes_end = selected_range.end > start + row.end && selected_range.start <= start + row.end;
                if from > to || (from == to && !takes_end) {
                    continue;
                }
                let layout = &laid.lines[row.line].unwrapped_layout;
                let origin = layout.x_for_index(row.start);
                let left = layout.x_for_index(from - start) - origin;
                let right = layout.x_for_index(to - start) - origin + if takes_end { px(6.) } else { px(0.) };
                let top = bounds.top() + line_height * at as f32 - scroll_y;
                selection.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + left, top),
                        point(bounds.left() + right, top + line_height),
                    ),
                    rgba(sel_bg),
                ));
            }
        }
        PrepaintState {
            lines: laid.lines,
            starts: laid.starts,
            rows,
            scroll_y,
            cursor: caret,
            code_blocks,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, line_height, scroll_ink) = {
            let input = self.input.read(cx);
            let p = input.palette;
            let ink = (input.is_thread_input && !input.state.is_empty())
                .then(|| rgb(crate::tokens::mix(p.canvas, p.text, 0.45)));
            (input.focus_handle.clone(), line_height(p), ink)
        };
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let inset = request_layout.borrow().inset.min(bounds.size.width);
        let ink = Bounds::from_corners(bounds.origin + point(inset, px(0.)), bounds.bottom_right());
        let scroll_y = prepaint.scroll_y;
        let lines = std::mem::take(&mut prepaint.lines);
        let focused = focus_handle.is_focused(window) && window.is_window_active();
        let code_blocks = std::mem::take(&mut prepaint.code_blocks);
        let selection = std::mem::take(&mut prepaint.selection);
        let caret = prepaint.cursor.take();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in code_blocks {
                window.paint_quad(quad);
            }
            let mut bg_top = bounds.top() - scroll_y;
            for line in &lines {
                let _ = line.paint_background(
                    point(ink.left(), bg_top),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                bg_top += line_height * (line.wrap_boundaries().len() + 1) as f32;
            }
            for quad in selection {
                window.paint_quad(quad);
            }
            let mut top = bounds.top() - scroll_y;
            for line in &lines {
                let _ = line.paint(point(ink.left(), top), line_height, TextAlign::Left, None, window, cx);
                top += line_height * (line.wrap_boundaries().len() + 1) as f32;
            }
            if focused && let Some(caret) = caret {
                window.paint_quad(caret);
            }
            let shown = bounds.size.height;
            let hidden = line_height * prepaint.rows as f32 - shown;
            if let Some(ink) = scroll_ink
                && let Some((top, height)) = crate::ui::scroll_thumb(shown.into(), hidden.into(), (-scroll_y).into())
            {
                let thumb = Bounds::new(
                    point(bounds.right() - px(3.), bounds.top() + px(top)),
                    size(px(3.), px(height)),
                );
                window.paint_quad(fill(thumb, ink).corner_radii(px(2.)));
            }
        });

        let rows = prepaint.rows;
        let starts = std::mem::take(&mut prepaint.starts);
        self.input.update(cx, |input, _| {
            input.scroll_y = scroll_y;
            input.laid = Laid {
                lines,
                starts,
                bounds: Some(ink),
            };
            input.rows = rows;
        });
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.writing.track_focus(&self.focus_handle, window, cx);
        div()
            .id("writing-field")
            .role(Role::MultilineTextInput)
            .aria_label(self.label)
            .aria_value(self.state.text().to_owned())
            .min_h_0()
            .flex_grow(1.)
            .when_some(self.writing.description(&self.state), |row, detail| {
                row.aria_description(detail)
            })
            .flex()
            .w_full()
            .key_context(if self.has_context_menu() {
                "Composer WritingMenu"
            } else {
                "Composer"
            })
            .when(self.has_context_menu(), |row| menu_keys(row, cx))
            .on_action(cx.listener(Self::open_editing))
            .on_action(cx.listener(|this, _: &UndoCorrection, _, cx| this.history(false, cx)))
            .on_action(cx.listener(|this, _: &RedoCorrection, _, cx| this.history(true, cx)))
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::take))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .text_color(rgb(self.palette.text))
            .line_height(line_height(self.palette))
            .text_size(self.palette.interface.px(TEXT_SIZE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .pl(px(2.))
                    .py(px(3.))
                    .overflow_hidden()
                    .child(ComposerElement { input: cx.entity() }),
            )
            .when_some(self.offered_suggestion().map(str::to_owned), |row, text| {
                row.child(
                    div()
                        .id("accept-suggestion")
                        .debug_selector(|| "accept-suggestion".into())
                        .role(Role::Button)
                        .aria_label(format!("Insert suggested message: {text}"))
                        .flex_none()
                        .ml(px(6.))
                        .mt(px(2.))
                        .px(px(6.))
                        .h(self.palette.grow(21.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(self.palette.line))
                        .text_color(rgb(self.palette.muted))
                        .text_size(self.palette.interface.px(12.))
                        .line_height(self.palette.interface.line(19.))
                        .cursor_pointer()
                        .hover(|d| d.text_color(rgb(self.palette.text)).bg(rgb(self.palette.surface)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if this.offered_suggestion() == Some(text.as_str()) {
                                w.focus(&this.focus_handle, cx);
                                cx.emit(ComposerEvent::AcceptSuggestion(text.clone()));
                            }
                        }))
                        .child("↹ Tab"),
                )
            })
    }
}

impl Focusable for Composer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

pub(crate) fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("shift-f10", OpenEditing, Some("Composer")),
        KeyBinding::new("menu", OpenEditing, Some("Composer")),
        KeyBinding::new("ctrl-z", UndoCorrection, Some("Composer")),
        KeyBinding::new("ctrl-shift-z", RedoCorrection, Some("Composer")),
        KeyBinding::new("backspace", Backspace, Some("Composer")),
        KeyBinding::new("delete", Delete, Some("Composer")),
        KeyBinding::new("left", Left, Some("Composer")),
        KeyBinding::new("right", Right, Some("Composer")),
        KeyBinding::new("up", Up, Some("Composer")),
        KeyBinding::new("down", Down, Some("Composer")),
        KeyBinding::new("shift-left", SelectLeft, Some("Composer")),
        KeyBinding::new("shift-right", SelectRight, Some("Composer")),
        KeyBinding::new("shift-up", SelectUp, Some("Composer")),
        KeyBinding::new("shift-down", SelectDown, Some("Composer")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Composer")),
        KeyBinding::new("ctrl-v", Paste, Some("Composer")),
        KeyBinding::new("ctrl-c", Copy, Some("Composer")),
        KeyBinding::new("ctrl-x", Cut, Some("Composer")),
        KeyBinding::new("home", Home, Some("Composer")),
        KeyBinding::new("end", End, Some("Composer")),
        KeyBinding::new("shift-enter", Newline, Some("Composer")),
        KeyBinding::new("tab", Take, Some("Composer")),
        KeyBinding::new("shift-tab", Outdent, Some("Composer")),
        KeyBinding::new("escape", Dismiss, Some("Composer")),
    ]);
}

#[cfg(test)]
mod tests {
    use crowbar_ui::TextBuffer;
    use crowbar_ui::spelling::Editing as ContextMenuItems;
    use crowbar_ui::text_input::ime;
    use gpui::{Bounds, Pixels, point, px, size};

    impl super::Composer {
        pub(crate) fn caret_and_text(&self) -> (Bounds<Pixels>, Bounds<Pixels>) {
            let text = self.laid.bounds.unwrap();
            let (row, x) = self.laid.place(self.state.cursor_offset()).unwrap();
            let line = super::line_height(self.palette);
            let top = line * row as f32 - self.scroll_y;
            (Bounds::new(text.origin + point(x, top), size(px(1.), line)), text)
        }
    }

    #[test]
    fn the_field_fits_as_many_complete_lines_as_the_space_allows() {
        use super::{MAX_LINES, box_height, whole_line_height};

        for size in crowbar_theme::typography::TextSize::STOPS {
            let mut p = crate::theme::Palette::default();
            p.ui = p.ui.with_text_size(size);
            let mut last = f32::from(box_height(1, p));
            for n in 1..=MAX_LINES {
                let height = f32::from(box_height(n, p));
                assert_eq!(whole_line_height(height.next_down(), p), last, "{size}");
                assert_eq!(whole_line_height(height, p), height, "{size}");
                assert_eq!(whole_line_height(height.next_up(), p), height, "{size}");
                last = height;
            }
            assert_eq!(whole_line_height(last * 2., p), last, "{size}");
        }
    }

    #[test]
    fn a_partial_clipboard_read_never_inserts_an_incomplete_comment() {
        use std::io::Read as _;

        struct Stalled;
        impl std::io::Read for Stalled {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }

        let part = (&b"Keep"[..]).chain(Stalled);
        assert!(super::read_text_stream_bounded(Box::new(part)).is_none());
    }

    #[gpui::test]
    fn a_pending_paste_cannot_follow_the_editor_to_another_quote(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Duration;

        let window = cx.add_empty_window();
        let input = window.new(|cx| super::Composer::new("Comment", 4096, cx));
        for (action, expected) in [
            ("stay", "On Friday"),
            ("reuse", "On "),
            ("close", ""),
            ("switch", "At "),
        ] {
            input.update(window, |input, cx| {
                input.begin_comment("On ".into(), cx);
                let delay = cx.background_executor().timer(Duration::from_secs(2));
                let read = cx.background_executor().spawn(async move {
                    delay.await;
                    Some("Friday".into())
                });
                input.receive_comment_paste(read, cx);
            });
            window.run_until_parked();
            input.update(window, |input, cx| {
                if matches!(action, "close" | "reuse") {
                    assert_eq!(input.take_comment(cx), "On ");
                }
                if action == "reuse" {
                    input.begin_comment("On ".into(), cx);
                } else if action == "switch" {
                    input.begin_comment("At ".into(), cx);
                }
            });
            window.executor().advance_clock(Duration::from_secs(3));
            window.run_until_parked();
            assert_eq!(input.read_with(window, |input, _| input.text()), expected, "{action}");
        }
    }

    #[gpui::test]
    fn a_text_offer_that_cannot_be_opened_leaves_the_existing_words_and_requires_correction(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;

        let window = cx.add_empty_window();
        let input = window.new(|cx| super::Composer::new("Goal", 4096, cx));
        input.update(window, |input, cx| {
            input.require_whole_paste();
            input.begin_note("Check the map".into(), cx);
            input.state.select_all();
            let mime = "text/plain";
            assert!(cx.open_clipboard_mime(mime).is_none());
            input.paste_offered_text(Some(&[mime.into()]), cx);
            assert_eq!(input.text(), "Check the map");
            assert_eq!(input.unresolved_paste(), Some(super::PasteFailure::Incomplete));
            input.paste_text("Check the index", cx);
            assert_eq!(input.text(), "Check the index");
            assert_eq!(input.unresolved_paste(), None);
        });
    }

    #[gpui::test]
    fn a_comment_reports_a_failed_paste_even_if_another_finishes(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Duration;

        let window = cx.add_empty_window();
        let input = window.new(|cx| super::Composer::new("Comment", 4096, cx));
        input.update(window, |input, cx| {
            input.begin_comment("On ".into(), cx);
            for (seconds, text) in [(1, None), (2, Some("Friday".to_owned()))] {
                let delay = cx.background_executor().timer(Duration::from_secs(seconds));
                let read = cx.background_executor().spawn(async move {
                    delay.await;
                    text
                });
                input.receive_comment_paste(read, cx);
            }
        });
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_secs(3));
        window.run_until_parked();
        input.update(window, |input, cx| {
            assert_eq!(input.text(), "On Friday");
            assert_eq!(input.comment_paste_status(), Some("Paste failed. Try again."));
            input.paste_text(".", cx);
            assert_eq!(input.comment_paste_status(), None);
        });
    }

    #[gpui::test]
    fn both_pastes_keep_their_place_in_an_open_comment(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Duration;

        let window = cx.add_empty_window();
        let input = window.new(|cx| super::Composer::new("Comment", 4096, cx));
        input.update(window, |input, cx| {
            input.begin_comment("On  at the pier".into(), cx);
            input.state.move_to(3);
            for (delay, words, typing) in [(1, "金曜日", " / "), (2, "café\r\n", "today")] {
                let delay = cx.background_executor().timer(Duration::from_secs(delay));
                let read = cx.background_executor().spawn(async move {
                    delay.await;
                    Some(words.into())
                });
                input.receive_comment_paste(read, cx);
                input.paste_text(typing, cx);
            }
        });
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_secs(3));
        window.run_until_parked();
        input.read_with(window, |input, _| {
            assert_eq!(input.text(), "On 金曜日 / café\ntoday at the pier");
            assert_eq!(input.cursor_offset(), "On 金曜日 / café\ntoday".len());
            assert_eq!(input.comment_paste_status(), None);
        });
    }

    #[gpui::test]
    fn a_slow_comment_paste_stays_ahead_of_typing_and_spares_a_new_selection(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Duration;

        let window = cx.add_empty_window();
        let input = window.new(|cx| super::Composer::new("Comment", 4096, cx));
        for typing in [true, false] {
            input.update(window, |input, cx| {
                input.begin_comment("For you".into(), cx);
                input.state.move_to(4);
                let delay = cx.background_executor().timer(Duration::from_secs(2));
                let read = cx.background_executor().spawn(async move {
                    delay.await;
                    Some("François\r\n".into())
                });
                input.receive_comment_paste(read, cx);
                if typing {
                    input.paste_text("and ", cx);
                } else {
                    input.state.select_all();
                }
            });
            window.run_until_parked();
            window.executor().advance_clock(Duration::from_secs(3));
            window.run_until_parked();
            input.read_with(window, |input, _| {
                assert!(!input.pasting_comment());
                if typing {
                    assert_eq!(input.comment_paste_status(), None);
                    assert_eq!(input.text(), "For François\nand you");
                    assert_eq!(input.cursor_offset(), "For François\nand ".len());
                } else {
                    assert_eq!(input.comment_paste_status(), Some("Paste failed. Try again."));
                    assert_eq!(input.text(), "For you");
                    assert_eq!(input.state.selected_range(), 0..7);
                }
            });
        }
    }

    #[gpui::test]
    fn composer_fits_the_current_draft_on_its_first_frame(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, ParentElement, Styled, div, point, px, size};

        let window = cx.add_empty_window();
        let input = window.new(|cx| super::Composer::new("Write", 4096, cx));
        for (draft, width, rows) in [
            ("First line.\nSecond line.\nThird line.", 300., 3),
            ("Just one line.", 300., 1),
            ("One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight\nNine", 300., 9),
            ("", 300., 1),
        ] {
            input.update(window, |input, cx| input.set_text(draft, cx));
            window.draw(point(px(0.), px(0.)), size(px(width), px(400.)), |_, _| {
                div().w(px(width)).child(input.clone())
            });
            input.read_with(window, |input, _| {
                let visible = rows.min(super::MAX_LINES);
                assert_eq!(input.rows, rows);
                let ink = input.laid.bounds.unwrap();
                assert_eq!(ink.left(), px(if draft.is_empty() { 6. } else { 2. }));
                assert_eq!(ink.right(), px(width));
                assert_eq!(
                    input.laid.bounds.unwrap().size.height,
                    px(visible as f32 * super::LINE_HEIGHT)
                );
                assert_eq!(input.scroll_y, px((rows - visible) as f32 * super::LINE_HEIGHT));
            });
        }
    }

    #[gpui::test]
    fn the_draft_shows_which_lines_are_in_view_when_only_one_fits(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, ParentElement, Styled, div, point, px, size};
        let window = cx.add_empty_window();
        window.simulate_resize(size(px(213.), px(133.)));
        let input = window.new(|cx| super::Composer::for_thread("", 4096, cx));
        for (text, at_top) in [
            ("Night watch", None),
            ("Night watch\nMap", Some(false)),
            ("Night watch\nMap", Some(true)),
            ("Map", None),
        ] {
            input.update(window, |input, cx| {
                input.set_text(text, cx);
                if at_top == Some(true) {
                    input.move_to(0, cx);
                }
            });
            window.draw(point(px(0.), px(0.)), size(px(160.), px(133.)), |_, _| {
                div()
                    .w(px(160.))
                    .flex()
                    .flex_col()
                    .max_h(super::box_height(1, crate::theme::Palette::default()))
                    .child(input.clone())
            });
            window.update(|w, cx| {
                let scale = w.scale_factor();
                let bounds = input.read(cx).laid.bounds.unwrap().scale(scale);
                let thumb = w.painted_quads().into_iter().find(|q| {
                    (q.bounds.size.width.0 - 3. * scale).abs() < 1.
                        && q.bounds.size.height.0 > 6. * scale
                        && q.bounds.left().0 >= bounds.right().0 - 5. * scale
                });
                assert_eq!(thumb.is_some(), at_top.is_some(), "{text} {at_top:?}");
                if let (Some(thumb), Some(top)) = (thumb, at_top) {
                    let edge = if top {
                        thumb.bounds.top().0 - bounds.top().0
                    } else {
                        bounds.bottom().0 - thumb.bounds.bottom().0
                    };
                    assert!(edge.abs() < 1. && thumb.bounds.size.height.0 < bounds.size.height.0);
                }
            });
        }
    }

    #[gpui::test]
    fn a_draft_beside_an_approval_scrolls_to_the_last_line_in_the_space_available(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, ParentElement, Styled, div, point, px, size};
        let window = cx.add_empty_window();
        window.simulate_resize(size(px(360.), px(480.)));
        let input = window.new(|cx| {
            let mut input = super::Composer::for_thread("", 4096, cx);
            input.set_text("One\nTwo\nThree\nFour\nFive\nSix", cx);
            input
        });
        let render = |window: &mut gpui::VisualTestContext| {
            window.draw(point(px(0.), px(0.)), size(px(300.), px(480.)), |_, _| {
                div()
                    .w(px(300.))
                    .flex()
                    .flex_col()
                    .max_h(super::box_height(2, crate::theme::Palette::default()))
                    .child(input.clone())
            });
        };
        render(window);
        let last = px(4. * super::LINE_HEIGHT);
        for (delta, expected) in [(1000., px(0.)), (-1000., last)] {
            window.update(|w, cx| {
                input.update(cx, |input, cx| {
                    let bounds = input.laid.bounds.unwrap();
                    assert_eq!(bounds.size.height, px(2. * super::LINE_HEIGHT));
                    if !input.manual_scroll {
                        assert_eq!(input.scroll_y, last);
                    }
                    input.on_scroll(
                        &gpui::ScrollEvent {
                            position: bounds.center(),
                            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
                            modifiers: Default::default(),
                            touch_phase: gpui::TouchPhase::Moved,
                            source: gpui::ScrollSource::Pointer,
                        },
                        w,
                        cx,
                    );
                });
            });
            render(window);
            assert_eq!(input.read_with(window, |input, _| input.scroll_y), expected);
        }
    }

    #[gpui::test]
    fn thread_draft_wraps_and_respects_the_viewport_limit_on_resize(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, ParentElement, Styled, div, point, px, size};

        let window = cx.add_empty_window();
        window.simulate_resize(size(px(420.), px(480.)));
        let input = window.new(|cx| {
            let mut input = super::Composer::for_thread("", 4096, cx);
            input.set_text(
                "Recheck turn 1 against the current files. What changed and what still holds?",
                cx,
            );
            input
        });
        for width in [90., 380., 90.] {
            window.draw(point(px(0.), px(0.)), size(px(width), px(480.)), |_, _| {
                div().w(px(width)).child(input.clone())
            });
            input.read_with(window, |input, _| {
                if width < 100. {
                    assert!(input.rows > 4);
                } else {
                    assert!((2..=4).contains(&input.rows));
                }
                let visible = input.rows.min(4);
                assert_eq!(
                    input.laid.bounds.unwrap().size.height,
                    px(visible as f32 * super::LINE_HEIGHT)
                );
                assert_eq!(input.scroll_y, px((input.rows - visible) as f32 * super::LINE_HEIGHT));
            });
        }
    }

    #[test]
    fn context_menu_enables_only_applicable_actions() {
        let mut buf = TextBuffer::new_multiline("", 64);
        assert_eq!(
            ContextMenuItems::for_buffer(&buf, false),
            ContextMenuItems {
                can_cut: false,
                can_copy: false,
                can_paste: false,
                can_select_all: false,
            }
        );
        buf.set_text("hello world");
        assert_eq!(
            ContextMenuItems::for_buffer(&buf, true),
            ContextMenuItems {
                can_cut: false,
                can_copy: false,
                can_paste: true,
                can_select_all: true,
            }
        );
        buf.select_all();
        assert_eq!(
            ContextMenuItems::for_buffer(&buf, false),
            ContextMenuItems {
                can_cut: true,
                can_copy: true,
                can_paste: false,
                can_select_all: true,
            }
        );
    }

    #[test]
    fn oversized_paste_truncates_on_utf8_boundary_and_reports_inserted_bytes() {
        let mut buf = TextBuffer::new_multiline("", 5);
        buf.set_text("ab");
        assert!(buf.paste_text("cdefgh"));
        assert_eq!(buf.text(), "abcde");
        assert_eq!(buf.cursor_offset(), 5);

        let mut utf8 = TextBuffer::new_multiline("", 4);
        utf8.set_text("a");
        assert!(utf8.paste_text("ééé"));
        assert_eq!(utf8.text(), "aé");
        assert!(utf8.text().is_char_boundary(utf8.cursor_offset()));

        assert!(!buf.replace_text_in_range(None, "x"));
        assert!(buf.replace_text_in_range(Some(2..5), ""));
        assert_eq!(buf.text(), "ab");
    }

    #[test]
    fn ime_ranges_cover_ascii_surrogates_past_end_empty_range_and_empty_text() {
        let cases = [
            ("hello world", 0..5, "hello", 0..5),
            ("hello world", 6..11, "world", 6..11),
            ("a🦀b🦀c", 1..4, "🦀b", 1..4),
            ("a🦀b🦀c", 2..4, "b", 3..4),
            ("a🦀b🦀c", 0..2, "a🦀", 0..3),
            ("a🦀b🦀c", 3..5, "b🦀", 3..6),
            ("a🦀b🦀c", 2..5, "b🦀", 3..6),
            ("a🦀b🦀c", 1..3, "🦀", 1..3),
            ("a🦀b🦀c", 2..2, "", 3..3),
            ("a🦀b", 0..99, "a🦀b", 0..4),
            ("a🦀b", 10..20, "", 4..4),
            ("hello", 2..2, "", 2..2),
            ("hello", 0..0, "", 0..0),
            ("hello", std::ops::Range { start: 4, end: 1 }, "", 4..4),
            ("", 0..0, "", 0..0),
            ("", 0..5, "", 0..0),
        ];
        for (text, req, expected_text, expected_actual) in cases {
            let mut state = TextBuffer::new_multiline("", 64);
            state.set_text(text);
            let mut actual = None;
            let got = ime::text_for_range(&state, &req, &mut actual);
            assert_eq!(got.as_deref(), Some(expected_text), "text={text:?} req={req:?}");
            assert_eq!(actual, Some(expected_actual), "text={text:?} req={req:?}");
        }

        let mut state = TextBuffer::new_multiline("", 64);
        state.set_text("a🦀b");
        state.select_all();
        let sel = ime::selected_text_range(&state);
        assert_eq!(sel.map(|s| (s.range, s.reversed)), Some((0..4, false)));
        state.move_to(state.text().len());
        state.select_to(1);
        let sel = ime::selected_text_range(&state);
        assert_eq!(sel.map(|s| (s.range, s.reversed)), Some((1..4, true)));
        assert_eq!(ime::marked_text_range(&state), None);
        state.replace_and_mark_text_in_range(Some(1..3), "🦀x", Some(0..3));
        assert_eq!(ime::marked_text_range(&state), Some(1..4));
    }
}

#[cfg(test)]
mod markdown_tests;
#[cfg(test)]
mod spelling_tests;
