use super::common::{device_name, fresh_click, tab_focus, toggled};
use crate::{Settings, layout, scroll, theme::Palette};
use crowbar_ui::{TEXT_LABEL, TEXT_SUPPORTING, bind_activate, compact::signal};
use gpui::{
    Context, Div, FocusHandle, KeyDownEvent, Pixels, ScrollHandle, Stateful, Window, div, prelude::*, px, rgb,
    transparent_black,
};
use std::cell::Cell;
use std::rc::Rc;

pub(super) fn stacked(window: &Window) -> bool {
    window.viewport_size().width < px(356.)
}

pub(super) fn notice<T>(
    state: &crate::async_state::AsyncState<T>,
    live: Option<bool>,
    completed: &'static str,
) -> Option<&'static str> {
    if state.is_loading() {
        Some("Reading…")
    } else if state.busy {
        Some("Saving…")
    } else if state.error().is_some() {
        None
    } else if live == Some(true) && !state.status.is_empty() {
        Some(completed)
    } else {
        live.map(super::common::scope_label)
    }
}

pub(super) struct Field {
    name: &'static str,
    caption: &'static str,
    description: Option<&'static str>,
    device_names: bool,
    focus: FocusHandle,
}

impl Field {
    pub(super) fn new(name: &'static str, cx: &mut Context<Settings>) -> Self {
        Self {
            name,
            caption: name,
            description: None,
            device_names: false,
            focus: tab_focus(cx),
        }
    }

    pub(super) fn device_names(mut self) -> Self {
        self.device_names = true;
        self
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(&self.focus, cx);
    }

    pub(super) fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub(super) fn caption(mut self, caption: &'static str) -> Self {
        self.caption = caption;
        self
    }

    pub(super) fn described_by(mut self, description: &'static str) -> Self {
        self.description = Some(description);
        self
    }
}

struct List {
    scroll: ScrollHandle,
    original_top: Pixels,
    top: Rc<Cell<Pixels>>,
    reader: FocusHandle,
    trigger: FocusHandle,
    items: Vec<FocusHandle>,
}

#[derive(Default)]
pub(super) struct Choices(Option<List>);

type Owner = fn(&mut Settings) -> &mut Choices;

impl Choices {
    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let Some(list) = &self.0 else { return false };
        window.focus(&list.trigger, cx);
        self.hide();
        cx.notify();
        true
    }

    pub(super) fn hide(&mut self) {
        if let Some(list) = self.0.take() {
            let mut offset = list.scroll.offset();
            offset.y += list.original_top - list.top.get();
            list.scroll.set_offset(offset);
        }
    }

    pub(super) fn prepare(&mut self, window: &Window) {
        if let Some(list) = &self.0
            && !list.reader.is_focused(window)
            && !list.items.iter().any(|item| item.is_focused(window))
        {
            self.hide();
        }
    }

    pub(super) fn rows<'a>(
        &'a self,
        owner: Owner,
        enabled: bool,
        p: Palette,
        w: &'a Window,
        cx: &'a Context<'a, Settings>,
    ) -> Rows<'a> {
        Rows {
            choices: self,
            single_line: false,
            location: None,
            owner,
            enabled,
            p,
            w,
            cx,
        }
    }
}

pub(super) struct Rows<'a> {
    choices: &'a Choices,
    single_line: bool,
    location: Option<(&'a ScrollHandle, &'a FocusHandle)>,
    owner: Owner,
    enabled: bool,
    p: Palette,
    w: &'a Window,
    cx: &'a Context<'a, Settings>,
}

pub(super) fn activate(
    row: Stateful<Div>,
    enabled: bool,
    cx: &Context<Settings>,
    action: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
) -> Stateful<Div> {
    let weak = cx.weak_entity();
    let row = row.on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default());
    bind_activate(fresh_click(row), enabled, move |w, cx| {
        let _ = weak.update(cx, |this, cx| action(this, w, cx));
    })
}

pub(super) fn control(focus: &FocusHandle, p: Palette, w: &Window, enabled: bool) -> Stateful<Div> {
    let focused = focus.is_focused(w);
    div()
        .id(focus)
        .track_focus(focus)
        .aria_disabled(!enabled)
        .map(|row| scroll::target(row, focused))
        .flex()
        .items_center()
        .min_w_0()
        .min_h(p.grow(32.))
        .px(px(7.))
        .py(px(4.))
        .gap(px(6.))
        .rounded(px(6.))
        .text_size(p.interface.px(TEXT_LABEL))
        .border_2()
        .border_color(transparent_black())
        .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
        .when(enabled, |d| {
            d.cursor_pointer().hover(move |s| s.bg(rgb(p.surface_elevated)))
        })
        .when(!enabled, |d| d.opacity(0.5))
}

impl<'a> Rows<'a> {
    pub(super) fn single_line(mut self, single_line: bool) -> Self {
        self.single_line = single_line;
        self
    }

    pub(super) fn within(mut self, scroll: &'a ScrollHandle, reader: &'a FocusHandle) -> Self {
        self.location = Some((scroll, reader));
        self
    }

    pub(super) fn row(
        &self,
        field: &Field,
        value: String,
        options: impl IntoIterator<Item = (String, bool)>,
        choose: impl Fn(&mut Settings, usize, &mut Context<Settings>) + 'static,
    ) -> Div {
        self.illustrated_row(field, value, options, |_| None::<gpui::Svg>, choose)
    }

    pub(super) fn illustrated_row<E: IntoElement + Styled>(
        &self,
        field: &Field,
        value: String,
        options: impl IntoIterator<Item = (String, bool)>,
        preview: impl Fn(usize) -> Option<E>,
        choose: impl Fn(&mut Settings, usize, &mut Context<Settings>) + 'static,
    ) -> Div {
        let Self {
            owner,
            p,
            w,
            cx,
            enabled,
            ..
        } = *self;
        let name = field.name;
        let list = self.choices.0.as_ref().filter(|list| list.trigger == field.focus);
        let open = list.is_some();
        let options = options.into_iter().collect::<Vec<_>>();
        let count = options.len();
        let selected = options.iter().position(|(_, chosen)| *chosen);
        let stacked = stacked(w) && !self.single_line;
        let caption_above = self.single_line && w.viewport_size().width < px(296.);
        let button = |focus: &FocusHandle| {
            control(focus, p, w, enabled).when(self.single_line, |row| {
                row.min_h(p.grow(24.))
                    .py_0()
                    .line_height(p.interface.line(16.))
                    .text_size(p.interface.px(TEXT_SUPPORTING))
            })
        };
        let label = format!("{name}: {value}");
        let text = |value: String| {
            let item = div().min_w_0();
            if field.device_names {
                item.child(device_name(value, p))
            } else {
                item.child(value)
            }
        };
        let pair = div()
            .flex()
            .flex_1()
            .min_w_0()
            .justify_between()
            .gap(px(8.))
            .when(stacked, |d| d.flex_col().gap(px(1.)))
            .when(!caption_above, |d| {
                d.child(div().font_weight(p.interface.emphasis()).child(field.caption))
            })
            .when(!stacked || !open || selected.is_none(), |d| {
                d.child(text(value).text_color(rgb(p.muted)))
            });
        let with_note = |group: Div| {
            group.when_some(field.description, |d, description| {
                d.child(
                    div()
                        .px(px(9.))
                        .pb(px(4.))
                        .text_size(p.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(p.muted))
                        .child(description),
                )
            })
        };
        let group = div().flex().flex_col().min_w_0().when(caption_above, |d| {
            d.child(
                div()
                    .px(px(9.))
                    .font_weight(p.interface.emphasis())
                    .text_size(p.interface.px(TEXT_LABEL))
                    .child(field.caption),
            )
        });
        if options.iter().all(|(_, chosen)| *chosen) {
            let group = group
                .debug_selector(move || name.into())
                .when(layout::Layout::fit(w) == layout::Layout::Compact, |group| {
                    group.line_height(p.interface.line(16.))
                });
            return with_note(
                group.child(
                    div()
                        .id(name)
                        .role(gpui::Role::Group)
                        .aria_label(label)
                        .when_some(field.description, gpui::StatefulInteractiveElement::aria_description)
                        .flex()
                        .min_w_0()
                        .min_h(p.grow(32.))
                        .pl(px(9.))
                        .pr(px(if stacked { 9. } else { 27. }))
                        .py(px(if stacked { 0. } else { 6. }))
                        .text_size(p.interface.px(TEXT_LABEL))
                        .child(pair),
                ),
            );
        }
        let focus = field.focus.clone();
        let main = button(&focus)
            .debug_selector(move || name.into())
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_expanded(open)
            .when_some(field.description, gpui::StatefulInteractiveElement::aria_description)
            .child(pair)
            .child(layout::disclosure(p, open));
        let top: Rc<Cell<Pixels>> = list.map_or_default(|item| item.top.clone());
        let position = top.clone();
        let location = self.location.map(|(scroll, reader)| (scroll.clone(), reader.clone()));
        let trigger = activate(main, enabled, cx, move |this, w, cx| {
            if open {
                owner(this).close(w, cx);
            } else {
                let items: Vec<_> = (0..count).map(|_| cx.focus_handle()).collect();
                w.focus(&items[selected.unwrap_or(0)], cx);
                let (scroll, reader) = location
                    .clone()
                    .unwrap_or_else(|| (this.navigation.content.clone(), this.navigation.reader.clone()));
                owner(this).0 = Some(List {
                    scroll,
                    original_top: top.get(),
                    top: top.clone(),
                    reader,
                    trigger: focus.clone(),
                    items,
                });
            }
            this.navigation.reveal = true;
            cx.notify();
        });
        let group = group
            .child(trigger)
            .on_children_prepainted(move |children, _, _| position.set(children[usize::from(caption_above)].top()));
        let Some(list) = list else { return with_note(group) };
        let apply = Rc::new(choose);
        let entries = options.into_iter().enumerate().map(|(index, (label, chosen))| {
            let row = button(&list.items[index])
                .role(gpui::Role::RadioButton)
                .aria_label(format!("{name}: {label}"))
                .aria_toggled(toggled(chosen))
                .when(chosen, |d| d.font_weight(p.interface.emphasis()))
                .child(div().w(px(14.)).flex_shrink_0().when(chosen, |mark| {
                    mark.debug_selector(|| "Selected option mark".into())
                        .flex()
                        .items_center()
                        .child(p.icon(crowbar_ui::Icon::Check, signal(p), 14.))
                }))
                .when_some(preview(index), |row, icon| row.child(icon.flex_none()))
                .child(text(label).flex_1());
            let apply = apply.clone();
            activate(row, enabled, cx, move |this, w, cx| {
                if owner(this).close(w, cx) {
                    this.navigation.reveal = true;
                    if !chosen {
                        apply(this, index, cx);
                    }
                }
            })
        });
        with_note(
            group.child(
                div()
                    .id("settings-choice-options")
                    .role(gpui::Role::RadioGroup)
                    .aria_label(name)
                    .flex()
                    .flex_col()
                    .pl(px(8.))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
                        let Some(list) = &owner(this).0 else { return };
                        let Some(index) = list.items.iter().position(|f| f.is_focused(w)) else {
                            return;
                        };
                        let next = match event.keystroke.key.as_str() {
                            "up" => index.saturating_sub(1),
                            "down" => (index + 1).min(count - 1),
                            "home" | "pageup" => 0,
                            "end" | "pagedown" => count - 1,
                            _ => return,
                        };
                        w.focus(&list.items[next], cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .children(entries),
            ),
        )
    }
}
