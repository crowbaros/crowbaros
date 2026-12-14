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
//! Shift+Enter begins a new line. While a list is open above the box
//! (`list_open`), Up, Down, Tab, and Escape pass through to whoever holds it,
//! and Left and Right too while the list has a rail (`rail_open`).

use std::cell::RefCell;
use std::io::Read as _;
use std::ops::Range;
use std::rc::Rc;

use crowbar_ui::TextBuffer;
use gpui::{prelude::*, *};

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
        Dismiss,
    ]
);

/// The size of the box's text, and the height of each of its lines.
const TEXT_SIZE: f32 = 14.;
const LINE_HEIGHT: f32 = 22.;
/// The most lines the box grows to before it scrolls.
pub(crate) const MAX_LINES: usize = 8;
const MAX_PASTE_TEXT_BYTES: usize = 256 * 1024;
const MENU_WIDTH: f32 = 172.;
const MENU_ITEM_HEIGHT: f32 = 28.;
const MENU_PAD: f32 = 5.;
const MENU_EDGE: f32 = 8.;
const MENU_ITEM_COUNT: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ComposerEvent {
    AcceptSuggestion(String),
    PasteRequested,
}

impl EventEmitter<ComposerEvent> for Composer {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ContextMenuItems {
    can_cut: bool,
    can_copy: bool,
    can_paste: bool,
    can_select_all: bool,
}

impl ContextMenuItems {
    fn for_buffer(state: &TextBuffer, can_paste: bool) -> Self {
        let has_selection = !state.selected_range().is_empty();
        Self {
            can_cut: has_selection,
            can_copy: has_selection,
            can_paste,
            can_select_all: !state.is_empty(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ContextMenuState {
    position: Point<Pixels>,
    items: ContextMenuItems,
}

fn place_context_menu(anchor: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    let menu_h = MENU_PAD * 2. + MENU_ITEM_COUNT as f32 * MENU_ITEM_HEIGHT;
    let max_x = (viewport.0 - MENU_WIDTH - MENU_EDGE).max(MENU_EDGE);
    let max_y = (viewport.1 - menu_h - MENU_EDGE).max(MENU_EDGE);
    let x = anchor.0.clamp(MENU_EDGE, max_x);
    let y = if anchor.1 + menu_h + MENU_EDGE <= viewport.1 {
        anchor.1.max(MENU_EDGE)
    } else {
        (anchor.1 - menu_h).clamp(MENU_EDGE, max_y)
    };
    (x, y)
}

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

fn read_text_stream_bounded(mut reader: Box<dyn std::io::Read + Send>) -> Option<String> {
    let mut buf = Vec::new();
    let _ = reader.by_ref().take(MAX_PASTE_TEXT_BYTES as u64).read_to_end(&mut buf);
    if buf.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    (!text.is_empty()).then_some(text)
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
    /// When true, Tab does not move focus out of this composer (used in modal popovers).
    pub(crate) trap_tab: bool,
    /// When true, Paste emits [`ComposerEvent::PasteRequested`] so the surface handles files, images, and text.
    pub(crate) is_thread_input: bool,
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
    context_menu: Option<ContextMenuState>,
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
            focus_handle: cx.focus_handle(),
            state: TextBuffer::new_multiline(placeholder, max_len),
            laid: Laid::default(),
            rows: 1,
            scroll_y: px(0.),
            manual_scroll: false,
            goal_x: None,
            is_selecting: false,
            context_menu: None,
        }
    }

    pub(crate) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.state.paste_text(text) {
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
        }
    }

    pub(crate) fn has_context_menu(&self) -> bool {
        self.context_menu.is_some()
    }

    pub(crate) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn text(&self) -> String {
        self.state.text().to_string()
    }

    /// Puts `text` in the box, with the caret after it.
    pub(crate) fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.state.text() == text {
            return;
        }
        self.state.set_text(text);
        self.goal_x = None;
        self.scroll_y = px(0.);
        self.manual_scroll = false;
        cx.notify();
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
                && self.context_menu.is_none()
        })
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.state.move_to(offset);
        self.manual_scroll = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.state.select_to(offset);
        self.manual_scroll = false;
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
        self.state.left();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.rail_open {
            return cx.propagate();
        }
        self.goal_x = None;
        self.manual_scroll = false;
        self.state.right();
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
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.manual_scroll = false;
        self.state.select_right();
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.manual_scroll = false;
        self.state.select_all();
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

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.state.backspace() {
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.state.delete() {
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if self.state.insert_newline() {
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
        }
    }

    fn take(&mut self, _: &Take, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_open {
            cx.propagate();
        } else if let Some(text) = self.offered_suggestion() {
            cx.emit(ComposerEvent::AcceptSuggestion(text.into()));
        } else if !self.trap_tab {
            window.focus_next(cx);
        }
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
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
        if let Some(offered) = cx.clipboard_mime_types() {
            let refs: Vec<&str> = offered.iter().map(String::as_str).collect();
            if let Some(mime) = crate::composer_attachments::select_text_mime(&refs)
                && let Some((owned, reader)) = cx.open_clipboard_mime(mime)
            {
                if owned {
                    if let Some(text) = read_text_stream_bounded(reader) {
                        self.paste_text(&text, cx);
                    }
                } else {
                    let read_task = cx
                        .background_executor()
                        .spawn(async move { read_text_stream_bounded(reader) });
                    cx.spawn(async move |this, cx| {
                        if let Some(text) = read_task.await {
                            let _ = this.update(cx, |composer, cx| composer.paste_text(&text, cx));
                        }
                    })
                    .detach();
                }
            }
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
        self.trigger_paste(cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
        if let Some(text) = self.state.copy_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let closed = self.context_menu.take().is_some();
        if let Some(text) = self.state.cut_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
        } else if closed {
            cx.notify();
        }
    }

    fn on_right_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus_handle, cx);
        let can_paste = clipboard_has_pasteable_content(self.is_thread_input, cx);
        self.context_menu = Some(ContextMenuState {
            position: event.position,
            items: ContextMenuItems::for_buffer(&self.state, can_paste),
        });
        cx.notify();
    }

    /// Renders the composer's right-click menu and full-window dismiss backdrop when open.
    /// Must be attached at the window root so coordinates and backdrop span the full viewport.
    pub(crate) fn context_menu_overlay(entity: &Entity<Self>, window: &Window, cx: &App) -> Option<Deferred> {
        let state = entity.read(cx);
        let menu = state.context_menu?;
        let p = state.palette;
        let viewport = window.viewport_size();
        let (left, top) = place_context_menu(
            (menu.position.x.into(), menu.position.y.into()),
            (viewport.width.into(), viewport.height.into()),
        );
        let hover_bg = if p.is_dark() {
            crowbar_theme::mix(p.canvas, p.surface, 0.7)
        } else {
            p.surface
        };
        let shadow = vec![BoxShadow {
            color: hsla(0., 0., 0., if p.is_dark() { 0.44 } else { 0.14 }),
            offset: point(px(0.), px(6.)),
            blur_radius: px(18.),
            spread_radius: px(-2.),
            inset: false,
        }];

        #[derive(Clone, Copy)]
        enum MenuAction {
            Cut,
            Copy,
            Paste,
            SelectAll,
        }

        let row = |id: &'static str, label: &'static str, shortcut: &'static str, enabled: bool, action: MenuAction| {
            let mut item = div()
                .id(id)
                .role(Role::MenuItem)
                .w_full()
                .h(px(MENU_ITEM_HEIGHT))
                .px(px(10.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(13.))
                .child(div().child(label))
                .child(div().text_size(px(11.)).text_color(rgb(p.muted)).child(shortcut));
            if enabled {
                let target = entity.clone();
                item = item
                    .text_color(rgb(p.text))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        target.update(cx, |this, cx| {
                            this.context_menu = None;
                            window.focus(&this.focus_handle, cx);
                            match action {
                                MenuAction::Cut => this.cut(&Cut, window, cx),
                                MenuAction::Copy => this.copy(&Copy, window, cx),
                                MenuAction::Paste => this.paste(&Paste, window, cx),
                                MenuAction::SelectAll => this.select_all(&SelectAll, window, cx),
                            }
                            cx.notify();
                        });
                    });
            } else {
                item = item
                    .text_color(rgb(p.muted))
                    .opacity(0.55)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            }
            item
        };

        let panel = div()
            .id("composer-context-menu")
            .role(Role::Menu)
            .aria_label("Text editing")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(MENU_WIDTH))
            .p(px(MENU_PAD))
            .rounded(px(10.))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(shadow)
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(row(
                "composer-menu-cut",
                "Cut",
                "Ctrl+X",
                menu.items.can_cut,
                MenuAction::Cut,
            ))
            .child(row(
                "composer-menu-copy",
                "Copy",
                "Ctrl+C",
                menu.items.can_copy,
                MenuAction::Copy,
            ))
            .child(row(
                "composer-menu-paste",
                "Paste",
                "Ctrl+V",
                menu.items.can_paste,
                MenuAction::Paste,
            ))
            .child(row(
                "composer-menu-select-all",
                "Select All",
                "Ctrl+A",
                menu.items.can_select_all,
                MenuAction::SelectAll,
            ));

        let dismiss_left = entity.clone();
        let dismiss_right = entity.clone();
        Some(
            deferred(
                div()
                    .id("composer-context-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        dismiss_left.update(cx, Self::close_context_menu);
                    })
                    .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                        cx.stop_propagation();
                        dismiss_right.update(cx, Self::close_context_menu);
                    })
                    .child(panel),
            )
            .with_priority(4),
        )
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.state.is_empty() {
            return 0;
        }
        let Some(bounds) = self.laid.bounds else {
            return 0;
        };
        let y = (position.y - bounds.top() + self.scroll_y).max(px(0.));
        let row = (f32::from(y) / LINE_HEIGHT).floor() as usize;
        self.laid.offset(row, (position.x - bounds.left()).max(px(0.)))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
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
        if self.is_thread_input {
            (f32::from(window.viewport_size().height) / 110.).clamp(2., MAX_LINES as f32) as usize
        } else {
            MAX_LINES
        }
    }

    fn text_height(&self, window: &Window) -> Pixels {
        px(self.rows.clamp(1, self.line_limit(window)) as f32 * LINE_HEIGHT)
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(LINE_HEIGHT)).y;
        let max_scroll = px(self.rows as f32 * LINE_HEIGHT) - self.text_height(window);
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

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.state.unmark_text();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.replace_text_in_range(range_utf16, new_text) {
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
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
            self.goal_x = None;
            self.manual_scroll = false;
            cx.notify();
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
        let top = bounds.top() + px(row as f32 * LINE_HEIGHT) - self.scroll_y;
        Some(Bounds::from_corners(
            point(bounds.left() + x, top),
            point(bounds.left() + x, top + px(LINE_HEIGHT)),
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
    runs: Vec<TextRun>,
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
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs: Vec<TextRun> = match input.state.marked_range().filter(|_| !is_empty) {
            Some(marked) => vec![
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end.saturating_sub(marked.start),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked.end),
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };
        Self {
            text: display_text,
            runs,
            wrap: None,
            lines: Vec::new(),
        }
    }

    fn lines(&mut self, width: Option<Pixels>, window: &Window) -> &mut Vec<WrappedLine> {
        let wrap = width.map(|width| (width - px(2.)).max(px(20.)));
        if self.lines.is_empty() || self.wrap != wrap {
            self.wrap = wrap;
            self.lines = window
                .text_system()
                .shape_text(self.text.clone(), px(TEXT_SIZE), &self.runs, wrap, None)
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
        let text = Rc::new(RefCell::new(ComposerText::new(input, window)));
        let measure = text.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let mut text = measure.borrow_mut();
            let lines = text.lines(width, window);
            let rows = lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum::<usize>();
            let width = width
                .unwrap_or_else(|| lines.iter().map(|line| line.width()).max().unwrap_or_default().ceil() + px(2.));
            size(width, px(rows.clamp(1, limit) as f32 * LINE_HEIGHT))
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
        let line_height = px(LINE_HEIGHT);

        let lines = std::mem::take(text.borrow_mut().lines(Some(bounds.size.width), window));
        let mut starts = Vec::with_capacity(lines.len());
        let mut at = 0;
        for line in &lines {
            starts.push(at);
            at += line.len() + 1;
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
        let caret_top = px(caret_row as f32 * LINE_HEIGHT);
        let height = bounds.size.height;
        let max_scroll = (px(rows as f32 * LINE_HEIGHT) - height).max(px(0.));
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
                let top = bounds.top() + px(at as f32 * LINE_HEIGHT) - scroll_y;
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
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let line_height = px(LINE_HEIGHT);
        let scroll_y = prepaint.scroll_y;
        let lines = std::mem::take(&mut prepaint.lines);
        let focused = focus_handle.is_focused(window) && window.is_window_active();
        let selection = std::mem::take(&mut prepaint.selection);
        let caret = prepaint.cursor.take();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in selection {
                window.paint_quad(quad);
            }
            let mut top = bounds.top() - scroll_y;
            for line in &lines {
                let _ = line.paint(
                    point(bounds.left(), top),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                top += px((line.wrap_boundaries().len() + 1) as f32 * LINE_HEIGHT);
            }
            if focused && let Some(caret) = caret {
                window.paint_quad(caret);
            }
        });

        let rows = prepaint.rows;
        let starts = std::mem::take(&mut prepaint.starts);
        self.input.update(cx, |input, _| {
            input.scroll_y = scroll_y;
            input.laid = Laid {
                lines,
                starts,
                bounds: Some(bounds),
            };
            input.rows = rows;
        });
    }
}

impl Render for Composer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w_full()
            .key_context("Composer")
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
            .line_height(px(LINE_HEIGHT))
            .text_size(px(TEXT_SIZE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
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
                        .h(px(21.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(self.palette.line))
                        .text_color(rgb(self.palette.muted))
                        .text_size(px(12.))
                        .line_height(px(19.))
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
        KeyBinding::new("escape", Dismiss, Some("Composer")),
    ]);
}

#[cfg(test)]
mod tests {
    use super::{
        ContextMenuItems, MENU_EDGE, MENU_ITEM_COUNT, MENU_ITEM_HEIGHT, MENU_PAD, MENU_WIDTH, place_context_menu,
    };
    use crowbar_ui::TextBuffer;
    use crowbar_ui::text_input::ime;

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
                assert_eq!(
                    input.laid.bounds.unwrap().size.height,
                    px(visible as f32 * super::LINE_HEIGHT)
                );
                assert_eq!(input.scroll_y, px((rows - visible) as f32 * super::LINE_HEIGHT));
            });
        }
    }

    #[gpui::test]
    fn thread_draft_wraps_and_respects_the_viewport_limit_on_resize(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, ParentElement, Styled, div, point, px, size};

        let window = cx.add_empty_window();
        window.simulate_resize(size(px(420.), px(480.)));
        let input = window.new(|cx| {
            let mut input = super::Composer::new("", 4096, cx);
            input.is_thread_input = true;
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
    fn context_menu_clamps_within_viewport() {
        let menu_h = MENU_PAD * 2. + MENU_ITEM_COUNT as f32 * MENU_ITEM_HEIGHT;
        let (x, y) = place_context_menu((390., 290.), (400., 300.));
        assert!(x + MENU_WIDTH + MENU_EDGE <= 400.1);
        assert!(y >= MENU_EDGE && y + menu_h + MENU_EDGE <= 300.1);

        let (x2, y2) = place_context_menu((20., 40.), (400., 300.));
        assert_eq!((x2, y2), (20., 40.));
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
