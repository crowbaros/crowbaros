// SPDX-License-Identifier: MIT

use super::{Kind, MAX_ROWS, Operation, Picker, ROW_GAP, ROW_HEIGHT, Row};
use crate::{
    model::Popover,
    theme::Palette,
    ui::{BAR_HEIGHT, Close, DOCK_HEIGHT, Next, Previous, hint, icon},
};
use crowbar_ui::{
    TextInput,
    compact::{shortcut, signal},
};
use gpui::{prelude::*, *};

pub(super) const FOOTER: f32 = 38.;
const STRIDE: f32 = ROW_HEIGHT + ROW_GAP;

struct Layout {
    top: f32,
    width: f32,
    title: f32,
    search: f32,
    rows: usize,
}

impl Layout {
    fn fit(size: Size<Pixels>) -> Self {
        let width = (f32::from(size.width) - 24.).clamp(1., 520.);
        let height = f32::from(size.height);
        let (title, search) = if height < 512. { (48., 40.) } else { (56., 48.) };
        let fixed = title + search + FOOTER + 8.;
        let available = height - fixed - BAR_HEIGHT - DOCK_HEIGHT - 16.;
        let rows = ((available / STRIDE) as usize).clamp(1, MAX_ROWS);
        let space = height - fixed - rows as f32 * STRIDE;
        let top = ((space + BAR_HEIGHT - DOCK_HEIGHT) / 2.).clamp(8., 56.);
        Self {
            top,
            width,
            title,
            search,
            rows,
        }
    }
}

impl Picker {
    fn header(&self, layout: &Layout, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let history = self.kind == Kind::History;
        let title = if history {
            "Clipboard history"
        } else {
            "Characters & emoji"
        };
        let revision = self.revision;
        div()
            .flex()
            .h(px(layout.title))
            .px(px(16.))
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("picker-title")
                            .role(Role::Heading)
                            .aria_label(title)
                            .text_size(px(if layout.width < 350. { 15. } else { 16. }))
                            .line_height(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_ellipsis()
                            .child(title),
                    )
                    .when(history, |d| {
                        d.child(
                            div()
                                .text_color(rgb(p.muted))
                                .text_size(px(11.5))
                                .line_height(px(15.))
                                .child("Clears on lock"),
                        )
                    }),
            )
            .when_some(self.action(), |d, op| {
                let label = match op {
                    Operation::Clear => "Clear history",
                    Operation::Read => "Retry",
                };
                let enabled = self.history.pending.is_none() && !self.input.read(cx).is_composing();
                let focused = self.action_focus.is_focused(w);
                d.child(
                    div()
                        .id(("history-action", revision))
                        .role(Role::Button)
                        .aria_label(label)
                        .track_focus(&self.action_focus)
                        .aria_disabled(!enabled)
                        .h(px(29.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .rounded(px(7.))
                        .px(px(9.))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .border_2()
                        .border_color(if focused {
                            rgb(signal(p.ui)).into()
                        } else {
                            transparent_black()
                        })
                        .when(focused, |d| d.bg(rgb(p.surface)))
                        .when(!enabled, |d| d.opacity(0.5))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(rgb(p.surface)))
                                .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                                    if !event.is_keyboard() && event.click_count() == 1 && this.revision == revision {
                                        this.activate(op, w, cx);
                                    }
                                }))
                        })
                        .child(label),
                )
            })
    }

    fn search(&self, layout: &Layout, p: Palette, cx: &mut Context<Self>) -> Div {
        let revision = self.revision;
        div()
            .h(px(layout.search))
            .flex()
            .items_center()
            .gap(px(9.))
            .pl(px(18.))
            .pr(px(12.))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    w.focus(&this.input.focus_handle(cx), cx);
                }),
            )
            .child(icon("search", p.muted, 18.))
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .when(!self.query.is_empty(), |d| {
                let reset = div()
                    .id(("reset-search", revision))
                    .role(Role::Button)
                    .aria_label("Reset search")
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child(icon("close", p.muted, 15.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.revision == revision && !this.input.read(cx).is_composing() {
                            this.input.update(cx, TextInput::clear);
                            w.focus(&this.input.focus_handle(cx), cx);
                        }
                    }));
                d.child(hint(reset, "Reset search".into(), p))
            })
    }

    fn row(&self, i: usize, p: Palette, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = self.rows[i];
        let text = self.text(row);
        let (label, detail, spoken) = match row {
            Row::Copy(_) => {
                let count = text.chars().count();
                let detail = if count == 1 {
                    "1 character".into()
                } else {
                    format!("{count} characters")
                };
                let preview: String = text
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(160)
                    .collect();
                let label = if preview.is_empty() {
                    "Whitespace".into()
                } else {
                    preview
                };
                let spoken = format!("Clipboard item {}, {detail}", i + 1);
                (label, detail, spoken)
            }
            Row::Character(symbol) => (symbol.name.into(), symbol.category.into(), symbol.name.to_owned()),
        };
        let show_detail = i == self.first
            || !matches!((self.rows[i - 1], row), (Row::Character(a), Row::Character(b)) if a.category == b.category);
        let ready = self.history.can_copy();
        let selected = self.selected.index() == Some(i) && !self.action_focus.is_focused(w) && ready;
        let color = signal(p.ui);
        let revision = self.revision;
        let first = self.first;
        div()
            .id(("picker-row", i))
            .role(Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(selected)
            .aria_disabled(!ready)
            .h(px(ROW_HEIGHT))
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .overflow_hidden()
            .when(selected, |d| d.bg(rgb(crowbar_theme::mix(p.canvas, color, 0.11))))
            .when(!selected && ready, |d| d.hover(move |s| s.bg(rgb(p.surface))))
            .when(!ready, |d| d.opacity(0.58))
            .when(self.kind == Kind::Characters, |d| {
                d.child(
                    div()
                        .w(px(34.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(24.))
                        .when(detail == "Emoji", |d| d.font_family("Noto Color Emoji"))
                        .when(selected && detail != "Emoji", |d| d.text_color(rgb(color)))
                        .child(text.to_owned()),
                )
            })
            .child(
                div()
                    .debug_selector(|| "Picker result name".into())
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(px(13.5))
                    .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(label),
            )
            .when(show_detail, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(rgb(p.muted))
                        .child(detail),
                )
            })
            .when(ready, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                        if event.click_count() == 1 && this.revision == revision && this.first == first {
                            this.copy(i, w, cx);
                        }
                    }))
            })
    }

    fn empty(&self, p: Palette) -> Stateful<Div> {
        let label = self.history.status().unwrap_or_else(|| {
            if self.kind == Kind::History && self.history.items.is_empty() {
                "Nothing copied yet"
            } else {
                "No matches"
            }
        });
        div()
            .id("picker-empty")
            .role(Role::Status)
            .aria_label(label)
            .h(px(ROW_HEIGHT))
            .px(px(12.))
            .rounded(px(8.))
            .bg(rgb(p.surface))
            .flex()
            .items_center()
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
    }

    fn footer(&self, layout: &Layout, p: Palette, w: &Window, cx: &App) -> Div {
        let total = self.rows.len();
        let bar = div()
            .h(px(FOOTER))
            .px(px(14.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(rgb(p.muted));
        if self.input.read(cx).is_composing() {
            let hint = "Finish typing to choose";
            return bar.child(
                div()
                    .id("picker-composing")
                    .role(Role::Status)
                    .aria_label(hint)
                    .child(hint),
            );
        }
        if self.action_focus.is_focused(w) && self.history.pending.is_none() {
            let action = if self.history.failed.is_some() {
                "retry"
            } else {
                "clear all"
            };
            return bar
                .child(shortcut("Enter", action, p.ui))
                .child(shortcut("Tab", "search", p.ui));
        }
        if let Some(status) = self.history.status() {
            return bar
                .when(total > 0, |d| {
                    d.child(
                        div()
                            .id("history-status")
                            .role(Role::Status)
                            .aria_label(status)
                            .text_ellipsis()
                            .child(status),
                    )
                })
                .when(self.history.failed.is_some(), |d| {
                    d.child(shortcut("Tab", "retry", p.ui))
                })
                .when(
                    total == 0 || layout.width >= 375. || self.history.failed.is_none(),
                    |d| d.child(shortcut("Esc", "close", p.ui)),
                );
        }
        if total == 0 {
            let hint = match self.kind {
                Kind::History if self.history.items.is_empty() => "Copy text in an app to keep it here.",
                Kind::History => "Try different text or reset the search.",
                Kind::Characters => "Try another name or keyword.",
            };
            return bar
                .child(div().min_w_0().text_ellipsis().child(hint))
                .when(layout.width >= 355., |d| d.child(shortcut("Esc", "close", p.ui)));
        }
        if self.selected == super::Selection::Lost {
            return bar
                .child("Selection removed")
                .child(shortcut("↑ ↓", "choose", p.ui))
                .when(layout.width >= 355., |d| d.child(shortcut("Esc", "close", p.ui)));
        }
        let count = if total > self.page_size {
            format!("{}–{} of {total}", self.first + 1, self.first + self.page_size)
        } else if total == 1 {
            "1 result".into()
        } else {
            format!("{total} results")
        };
        bar.child(div().flex_1().min_w_0().text_ellipsis().child(count))
            .when(total > 1 && layout.width >= 355., |d| {
                d.child(shortcut("↑ ↓", "choose", p.ui))
            })
            .child(shortcut("Enter", "copy", p.ui))
            .child(shortcut("Esc", "close", p.ui))
    }
}

impl Render for Picker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Layout::fit(w.viewport_size());
        if self.page_size != layout.rows {
            self.page_size = layout.rows;
            self.reveal();
            self.revision += 1;
        }
        let p = self.model.read(cx).palette();
        self.input.update(cx, |input, _| input.set_palette(p.ui));
        let revision = self.revision;
        let mut body = div()
            .id(("picker-body", revision))
            .px(px(8.))
            .pt(px(8.))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));
        if self.rows.is_empty() {
            body = body.child(self.empty(p));
        } else {
            body = body
                .role(Role::ListBox)
                .aria_label(if self.kind == Kind::History {
                    "Copied text"
                } else {
                    "Characters"
                })
                .children(
                    (self.first..self.rows.len())
                        .take(self.page_size)
                        .map(|i| self.row(i, p, w, cx)),
                );
        }
        let panel = div()
            .id("picker-panel")
            .debug_selector(|| "Picker panel".into())
            .w(px(layout.width))
            .flex()
            .flex_col()
            .rounded(px(13.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgba((p.text << 8) | 0x24))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(move |this, event, w, cx| {
                if this.revision == revision {
                    this.scroll(event, w, cx);
                }
            }))
            .child(self.header(&layout, p, w, cx))
            .child(self.search(&layout, p, cx))
            .child(body)
            .child(self.footer(&layout, p, w, cx));
        div()
            .id("picker-backdrop")
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(layout.top))
            .bg(rgba(0x080d1270))
            .font_family("Manrope")
            .text_size(px(13.))
            .text_color(rgb(p.text))
            .key_context("ClipboardPicker")
            .on_action(cx.listener(|this, _: &Next, w, cx| this.step(1, w, cx)))
            .on_action(cx.listener(|this, _: &Previous, w, cx| this.step(-1, w, cx)))
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}
