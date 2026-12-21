// SPDX-License-Identifier: MIT
//! Bar clock month calendar and quick timer popover.

use super::{CalendarCell, CalendarMonth, TIMER_PRESETS_SECS, WEEKDAY_HEADERS, month_grid};
use crate::{
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    quick_timer::{Phase, QuickTimer},
    theme::Palette,
    ui::{Close, NextMonth, PrevMonth, bar_strip, hint, layer},
};
use chrono::Datelike;
use crowbar_ui::Icon;
use crowbar_ui::{
    FocusPool, bind_activate,
    compact::{focus_ring, signal},
};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Control {
    Today,
    Previous,
    Next,
    Duration(u32),
    Reset,
    Toggle,
}

pub(crate) struct CalendarPopover {
    model: Entity<Model>,
    focus: FocusHandle,
    month: CalendarMonth,
    controls: FocusPool<Control>,
    scroll: ScrollHandle,
    viewport: Size<Pixels>,
}

impl Popover for CalendarPopover {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).popover::<Self>().is_some() {
            log::info!("SHELL calendar open=false");
        }
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl CalendarPopover {
    fn compact(&self) -> bool {
        self.viewport.width < px(320.) || self.viewport.height < px(166.)
    }

    fn short(&self) -> bool {
        self.viewport.height < px(440.)
    }

    fn order(&self, timer: QuickTimer) -> Vec<Control> {
        let mut order = Vec::new();
        if self.month != CalendarMonth::current() {
            order.push(Control::Today);
        }
        order.extend([Control::Previous, Control::Next]);
        order.push(if timer.phase == Phase::Ready {
            Control::Duration(timer.preset_secs)
        } else {
            Control::Reset
        });
        order.push(Control::Toggle);
        order
    }

    fn focused(&self, id: Control, w: &Window) -> bool {
        self.controls.get(&id).is_some_and(|handle| handle.is_focused(w))
    }

    fn reveal(&self, id: Control) {
        match id {
            Control::Today | Control::Previous | Control::Next => self.scroll.scroll_to_item(0),
            Control::Duration(_) | Control::Reset | Control::Toggle => self.scroll.scroll_to_item(2),
        }
    }

    fn select(&mut self, id: Control, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.controls.handle(id, cx), cx);
        self.reveal(id);
        cx.notify();
    }

    fn activate(&mut self, id: Control, w: &mut Window, cx: &mut Context<Self>) {
        let target = match id {
            Control::Previous => {
                self.month = self.month.prev();
                Control::Previous
            }
            Control::Next => {
                self.month = self.month.next();
                Control::Next
            }
            Control::Today => {
                self.month = CalendarMonth::current();
                w.focus(&self.focus, cx);
                self.reveal(id);
                cx.notify();
                return;
            }
            Control::Duration(secs) => {
                self.model.update(cx, |m, _| m.timer = QuickTimer::with_preset(secs));
                id
            }
            Control::Reset => {
                self.model.update(cx, |m, _| m.timer.reset());
                Control::Duration(self.model.read(cx).timer.preset_secs)
            }
            Control::Toggle => {
                self.model
                    .update(cx, |m, cx| m.timer.toggle(cx.background_executor().now()));
                id
            }
        };
        self.select(target, w, cx);
    }

    fn step(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        let presets = TIMER_PRESETS_SECS;
        if let Some(index) = presets.iter().position(|s| self.focused(Control::Duration(*s), w)) {
            let offset = if forward { 1 } else { presets.len() - 1 };
            self.activate(Control::Duration(presets[(index + offset) % presets.len()]), w, cx);
        } else {
            self.month = if forward { self.month.next() } else { self.month.prev() };
            if !self.focused(Control::Previous, w) && !self.focused(Control::Next, w) {
                w.focus(&self.focus, cx);
            }
            self.reveal(Control::Today);
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.control || mods.platform || mods.function || mods.alt || (mods.shift && key.key != "tab") {
            return;
        }
        let timer = self.model.read(cx).timer;
        match key.key.as_str() {
            "home" => self.activate(Control::Today, w, cx),
            "tab" => {
                let order = self.order(timer);
                let current = order.iter().position(|id| self.focused(*id, w));
                let next = if mods.shift {
                    (current.unwrap_or(0) + order.len() - 1) % order.len()
                } else {
                    current.map_or(0, |ix| (ix + 1) % order.len())
                };
                self.select(order[next], w, cx);
            }
            "up" | "down" if self.focused(Control::Duration(timer.preset_secs), w) => {
                self.step(key.key == "down", w, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl CalendarPopover {
    fn control(&mut self, id: Control, name: &str, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let compact = self.compact();
        let handle = self.controls.handle(id, cx);
        let model = self.model.read(cx);
        let p = model.palette();
        let control = div()
            .id(SharedString::from(format!("calendar-{id:?}")))
            .track_focus(&handle)
            .aria_label(name.to_owned())
            .flex()
            .items_center()
            .justify_center()
            .h(p.grow(28.))
            .rounded(px(7.))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(p.interface.px(if compact { 11.5 } else { 12.5 }))
            .font_weight(p.interface.emphasis())
            .when(handle.is_focused(w) && w.last_input_was_keyboard(), |d| {
                focus_ring(d, p.ui)
            });
        let control = match id {
            Control::Duration(secs) => {
                let selected = model.timer.preset_secs == secs;
                control
                    .role(Role::RadioButton)
                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                    .flex_1()
                    .min_w_0()
                    .when(selected, |d| d.bg(rgb(p.canvas)).text_color(rgb(signal(p.ui))))
                    .when(!selected, |d| d.hover(move |s| s.bg(rgba((p.text << 8) | 0x0f))))
                    .child(format!("{} min", secs / 60))
            }
            Control::Toggle => control
                .role(Role::Button)
                .flex_none()
                .w(p.grow(if compact { 66. } else { 76. }))
                .h(p.grow(if compact { 30. } else { 32. }))
                .bg(rgb(p.accent))
                .text_color(rgb(p.on_accent))
                .hover(|s| s.opacity(0.88))
                .child(name.to_owned()),
            Control::Previous | Control::Next => {
                let chevron = if id == Control::Previous {
                    Icon::ChevronLeft
                } else {
                    Icon::ChevronRight
                };
                hint(
                    control
                        .role(Role::Button)
                        .h(px(28.))
                        .w(px(if compact { 26. } else { 28. }))
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(p.icon(chevron, p.text, 16.)),
                    name.into(),
                    p,
                )
            }
            Control::Today | Control::Reset => control
                .role(Role::Button)
                .px(px(if compact { 4. } else { 7. }))
                .when(id == Control::Today, |d| d.text_color(rgb(signal(p.ui))))
                .hover(move |s| s.bg(rgba((p.text << 8) | 0x12)))
                .child(name.to_owned()),
        };
        let weak = cx.weak_entity();
        bind_activate(control, true, move |w, cx| {
            let _ = weak.update(cx, |this, cx| this.activate(id, w, cx));
        })
    }

    fn header(&mut self, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let compact = self.compact();
        let title = self.month.title();
        let label = if compact {
            format!("{title:.3} {}", self.month.year)
        } else {
            title.clone()
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(if compact { 2. } else { 6. }))
            .pt(px(4.))
            .pr(px(4.))
            .pl(px(if compact { 4. } else { 8. }))
            .child(
                div()
                    .id("calendar-month")
                    .role(Role::Heading)
                    .aria_label(title)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(if compact { 14. } else { 16. }))
                    .line_height(p.interface.line(22.))
                    .font_weight(FontWeight::BOLD)
                    .child(label),
            )
            .when(self.month != CalendarMonth::current(), |row| {
                row.child(self.control(Control::Today, "Today", w, cx))
            })
            .child(self.control(Control::Previous, "Previous month", w, cx))
            .child(self.control(Control::Next, "Next month", w, cx))
    }

    fn calendar(&self, p: Palette) -> Stateful<Div> {
        let tight = self.compact() || self.short();
        let today = chrono::Local::now().date_naive();
        let cells = month_grid(self.month.year, self.month.month, today);
        let adjacent = crowbar_theme::ensure_contrast(crowbar_theme::mix(p.canvas, p.text, 0.60), p.canvas, 4.5);
        div()
            .id("calendar-grid")
            .role(Role::Table)
            .aria_label(self.month.title())
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(if tight { 2. } else { 4. }))
            .child(div().flex().children(WEEKDAY_HEADERS.into_iter().map(|day| {
                div()
                    .flex_1()
                    .h(p.grow(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(p.interface.px(11.5))
                    .font_weight(p.interface.emphasis())
                    .text_color(rgb(p.muted))
                    .child(day)
            })))
            .children(cells.chunks(7).enumerate().map(|(index, week)| {
                div()
                    .id(("calendar-week", index))
                    .role(Role::Row)
                    .aria_label(format!("Week {}", index + 1))
                    .flex()
                    .children(week.iter().map(|cell| {
                        let prefix = if cell.is_today { "Today, " } else { "" };
                        div()
                            .id(("date", cell.date.day() as usize))
                            .role(Role::Cell)
                            .aria_label(format!("{prefix}{}", cell.date.format("%A, %B %-d, %Y")))
                            .flex_1()
                            .flex()
                            .justify_center()
                            .child(day_label(cell, p, tight, adjacent))
                    }))
            }))
    }

    fn timer(&mut self, timer: QuickTimer, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let (state, action) = match timer.phase {
            Phase::Ready => ("Quick Timer", "Start"),
            Phase::Running(_) => ("Running", "Pause"),
            Phase::Paused => ("Paused", "Resume"),
            Phase::Finished => ("Timer complete", "Restart"),
        };
        let compact = self.compact();
        let ready = timer.phase == Phase::Ready;
        let time = timer.formatted();
        let row = div()
            .flex()
            .items_center()
            .gap(px(if compact { 5. } else { 9. }))
            .child(
                div()
                    .id("timer-state")
                    .role(Role::Timer)
                    .aria_label(format!("{state}, {time}"))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(p.interface.px(if compact { 11.5 } else { 12. }))
                            .line_height(p.interface.line(if compact { 15. } else { 18. }))
                            .font_weight(p.interface.emphasis())
                            .text_color(rgb(if timer.phase == Phase::Finished {
                                signal(p.ui)
                            } else {
                                p.muted
                            }))
                            .child(state),
                    )
                    .child(
                        div()
                            .font(p.mono.font())
                            .text_size(p.mono.px(if compact { 18. } else { 22. }))
                            .line_height(p.mono.line(if compact { 21. } else { 27. }))
                            .font_weight(p.mono.emphasis())
                            .child(time),
                    ),
            )
            .when(!ready && !compact, |row| {
                row.child(self.control(Control::Reset, "Reset", w, cx))
            })
            .child(self.control(Control::Toggle, action, w, cx));
        let detail = div()
            .flex()
            .h(p.grow(28.))
            .items_center()
            .gap(px(if compact { 2. } else { 6. }));
        let detail = if ready {
            detail
                .id("timer-duration")
                .role(Role::RadioGroup)
                .aria_label("Timer duration")
                .children(TIMER_PRESETS_SECS.into_iter().map(|secs| {
                    let name = format!("{} minute{}", secs / 60, if secs == 60 { "" } else { "s" });
                    self.control(Control::Duration(secs), &name, w, cx)
                }))
                .into_any_element()
        } else {
            detail
                .gap(px(if compact { 7. } else { 12. }))
                .child(
                    div()
                        .flex_1()
                        .h(px(5.))
                        .rounded_full()
                        .bg(rgba((p.text << 8) | 0x25))
                        .child(
                            div()
                                .w(relative(timer.progress()))
                                .h_full()
                                .rounded_full()
                                .bg(rgb(signal(p.ui))),
                        ),
                )
                .child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(format!("{} min", timer.preset_secs / 60)),
                )
                .when(compact, |row| row.child(self.control(Control::Reset, "Reset", w, cx)))
                .into_any_element()
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .p(px(if compact { 6. } else { 12. }))
            .gap(px(if compact { 4. } else { 10. }))
            .rounded(px(10.))
            .bg(rgb(p.surface))
            .child(row)
            .child(detail)
    }
}

fn day_label(cell: &CalendarCell, p: Palette, tight: bool, adjacent: u32) -> Div {
    div()
        .size(p.grow(if tight { 24. } else { 28. }))
        .flex()
        .items_center()
        .justify_center()
        .when(cell.is_today, |d| {
            d.rounded_full()
                .bg(rgb(p.accent))
                .text_color(rgb(p.on_accent))
                .font_weight(FontWeight::BOLD)
        })
        .when(!cell.is_today && !cell.in_month, |d| {
            d.text_size(p.interface.px(11.5)).text_color(rgb(adjacent))
        })
        .child(cell.date.day().to_string())
}

impl Render for CalendarPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let p = model.palette();
        let timer = model.timer;
        let viewport = window.viewport_size();
        let order = self.order(timer);
        let focused = order.into_iter().find(|id| self.focused(*id, window));
        if focused.is_none() && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if self.viewport != viewport {
            self.viewport = viewport;
            if let Some(id) = focused {
                self.reveal(id);
            }
        }
        let compact = self.compact();
        let margin = if compact { 4. } else { 8. };
        let bar = bar_strip(p.text_size(), viewport.width.into());
        let (top, bottom, gap) = if compact {
            (6., 6., 7.)
        } else if self.short() {
            (8., 8., 9.)
        } else {
            (8., 12., 10.)
        };
        let panel = div()
            .id("calendar-panel")
            .w((viewport.width - px(if compact { 12. } else { 24. })).clamp(px(1.), p.grow(336.)))
            .max_h((viewport.height - px(bar + 2. * margin)).max(px(40.)))
            .px(px(if compact { 6. } else { 12. }))
            .pt(px(top))
            .pb(px(bottom))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.22)))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(13.))
            .line_height(p.interface.line(18.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let content = div()
            .id("calendar-content")
            .role(Role::Group)
            .aria_label("Calendar and Quick Timer")
            .flex()
            .flex_col()
            .gap(px(gap))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, w, cx| {
                if this.scroll.max_offset().y > px(0.) {
                    w.focus(&this.focus, cx);
                    cx.notify();
                }
            }))
            .child(self.header(p, window, cx))
            .child(self.calendar(p))
            .child(self.timer(timer, p, window, cx));

        div()
            .id("calendar-backdrop")
            .key_context("Calendar")
            .track_focus(&self.focus)
            .size_full()
            .pt(px(bar + margin))
            .flex()
            .items_start()
            .justify_center()
            .font(p.interface.font())
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_action(cx.listener(|this, _: &PrevMonth, w, cx| this.step(false, w, cx)))
            .on_action(cx.listener(|this, _: &NextMonth, w, cx| this.step(true, w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel.child(content))
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<CalendarPopover>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    close_active_popover(&model, cx);
    log::info!("SHELL calendar open=true");
    let model2 = model.clone();
    let result = cx.open_window(
        layer(
            "calendar",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|_| CalendarPopover {
                model: model2,
                focus,
                month: CalendarMonth::current(),
                controls: FocusPool::new(),
                scroll: ScrollHandle::new(),
                viewport: Size::default(),
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening calendar: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Palette, day_label, month_grid};
    use crowbar_theme::typography::Weight;
    use gpui::{FontWeight, Styled};

    #[test]
    fn calendar_dates_keep_the_selected_weight_except_for_today() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let grid = month_grid(2026, 11, today);
        let mut p = Palette::default();
        for weight in [Weight::Regular, Weight::Semibold, Weight::Bold] {
            p.interface.weight = weight;
            for cell in &grid {
                let mut label = day_label(cell, p, false, p.muted);
                let actual = label.text_style().font_weight.unwrap_or(p.interface.weight());
                let expected = if cell.is_today {
                    FontWeight::BOLD
                } else {
                    p.interface.weight()
                };
                assert_eq!(actual, expected, "{cell:?} {weight:?}");
            }
        }
    }
}
