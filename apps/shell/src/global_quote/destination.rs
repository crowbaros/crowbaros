use super::{GlobalQuotePopover, Palette, QuoteChoice, icon};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{prelude::*, *};

pub(super) struct Picker {
    search: Entity<TextInput>,
    choices: Vec<QuoteChoice>,
    matches: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl Picker {
    fn filter(&mut self, query: &str) {
        let query = query.to_lowercase();
        let terms = query.split_whitespace().collect::<Vec<_>>();
        self.matches = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                let mut text = format!("{} {}", choice.title, choice.detail).to_lowercase();
                if let super::QuoteTarget::NewInProject(project) = &choice.target {
                    for folder in &project.folders {
                        text.push(' ');
                        text.push_str(&folder.to_lowercase());
                    }
                }
                terms.iter().all(|term| text.contains(term)).then_some(index)
            })
            .collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }
}

impl GlobalQuotePopover {
    pub(super) fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preparing_image() {
            return;
        }
        let model = self.model.read(cx);
        let palette = model.palette().ui;
        let mut choices = model.agent.quote_target_options();
        if !self.images.is_empty() {
            choices.retain(|option| model.agent.accepts_image_quote(&option.target));
        }
        let selected = choices
            .iter()
            .position(|choice| *choice == self.destination)
            .unwrap_or(0);
        let search = cx.new(|cx| {
            let mut field = TextInput::new("Find a project, thread or draft", 256, cx)
                .with_aria_label("Find a project, thread or draft")
                .with_style(TextInputStyle::Bare)
                .with_text_size(14.)
                .with_line_height(palette.interface.px(20.).into())
                .with_inner_height(palette.grow(24.).into())
                .with_inner_padding(4.)
                .with_submit_cancel_keys(false);
            field.set_palette(palette);
            field
        });
        let subscription = cx.subscribe(&search, |this, input, event, cx| {
            if *event == TextInputEvent::Changed
                && let Some(picker) = &mut this.picker
            {
                picker.filter(input.read(cx).text());
                cx.notify();
            }
        });
        window.focus(&search.focus_handle(cx), cx);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(selected);
        self.picker = Some(Picker {
            search,
            matches: (0..choices.len()).collect(),
            choices,
            selected,
            scroll,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        window.focus(&self.comment_input.focus_handle(cx), cx);
        cx.notify();
    }

    fn choose(&mut self, choice: QuoteChoice, window: &mut Window, cx: &mut Context<Self>) {
        self.destination = choice;
        self.notice = None;
        self.close_picker(window, cx);
    }

    pub(super) fn destination_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if mods.alt || mods.platform || mods.function || mods.shift {
            return;
        }
        if mods.control && key == "i" && self.snapshot.is_some() && self.picker.is_none() {
            cx.stop_propagation();
            if !event.is_held {
                self.toggle_snapshot(window, cx);
            }
            return;
        }
        if mods.control && key == "p" && !event.is_held {
            cx.stop_propagation();
            if self.picker.is_some() {
                self.close_picker(window, cx);
            } else {
                self.open_picker(window, cx);
            }
            return;
        }
        let Some(picker) = &mut self.picker else { return };
        if mods.control || picker.search.read(cx).is_composing() {
            return;
        }
        let len = picker.matches.len();
        match key {
            "up" if len > 0 => picker.selected = (picker.selected + len - 1) % len,
            "down" if len > 0 => picker.selected = (picker.selected + 1) % len,
            "home" => picker.selected = 0,
            "end" => picker.selected = len.saturating_sub(1),
            "enter" => {
                cx.stop_propagation();
                if !event.is_held
                    && let Some(&index) = picker.matches.get(picker.selected)
                {
                    let choice = picker.choices[index].clone();
                    self.choose(choice, window, cx);
                }
                return;
            }
            "escape" => {
                cx.stop_propagation();
                self.close_picker(window, cx);
                return;
            }
            _ => return,
        }
        cx.stop_propagation();
        picker.scroll.scroll_to_item(picker.selected);
        cx.notify();
    }

    fn edge(&mut self, last: bool, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker
            && !picker.search.read(cx).is_composing()
        {
            picker.selected = if last {
                picker.matches.len().saturating_sub(1)
            } else {
                0
            };
            picker.scroll.scroll_to_item(picker.selected);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn destination_button(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = &self.destination;
        div()
            .id("global-quote-target")
            .role(Role::Button)
            .aria_label(format!("Change destination, {}, {}", choice.title, choice.detail))
            .aria_keyshortcuts("Control+P")
            .aria_expanded(self.picker.is_some())
            .w_full()
            .flex_none()
            .px(px(9.))
            .py(px(7.))
            .rounded(px(6.))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |s| s.border_color(rgb(p.accent)))
            .on_click(cx.listener(|this, _, w, cx| {
                if this.picker.is_some() {
                    this.close_picker(w, cx);
                } else {
                    this.open_picker(w, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child("To"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(p.interface.px(13.))
                            .line_height(p.interface.px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(choice.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(12.))
                            .line_height(p.interface.px(17.))
                            .text_color(rgb(p.muted))
                            .child(choice.detail.clone()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(p.interface.px(11.))
                    .text_color(rgb(p.muted))
                    .child("Ctrl+P"),
            )
            .child(icon("chevron-down", p.muted, 12.))
    }

    pub(super) fn render_picker(&self, picker: &Picker, p: Palette, max_height: f32, cx: &mut Context<Self>) -> Div {
        let mut list = div()
            .id("global-quote-target-list")
            .role(Role::ListBox)
            .aria_label("Quote destination")
            .w_full()
            .max_h(px(max_height.clamp(100., 270.)))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll)
            .rounded(px(6.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .p(px(4.))
            .flex()
            .flex_col()
            .gap(px(2.));
        if picker.matches.is_empty() {
            list = list.child(
                div()
                    .p(px(8.))
                    .text_color(rgb(p.muted))
                    .child("No matching destinations"),
            );
        }
        for (at, &index) in picker.matches.iter().enumerate() {
            let choice = picker.choices[index].clone();
            let selected = at == picker.selected;
            list = list.child(
                div()
                    .id(SharedString::from(format!("global-quote-opt-{index}")))
                    .role(Role::ListBoxOption)
                    .aria_label(format!("{}, {}", choice.title, choice.detail))
                    .aria_selected(selected)
                    .when(selected, StatefulInteractiveElement::aria_active_descendant)
                    .w_full()
                    .flex_none()
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(transparent_black())
                    .when(selected, |el| el.bg(rgb(p.surface)).border_color(rgb(p.focus)))
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child(
                        div()
                            .text_size(p.interface.px(13.))
                            .line_height(p.interface.px(18.))
                            .text_color(rgb(p.text))
                            .text_ellipsis()
                            .child(choice.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(12.))
                            .line_height(p.interface.px(17.))
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(choice.detail.clone()),
                    )
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, w, cx| this.choose(choice.clone(), w, cx))),
            );
        }
        div()
            .capture_action(cx.listener(|this, _: &crowbar_ui::text_input::Home, _, cx| this.edge(false, cx)))
            .capture_action(cx.listener(|this, _: &crowbar_ui::text_input::End, _, cx| this.edge(true, cx)))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .px(px(6.))
                    .py(px(4.))
                    .border_1()
                    .border_color(rgb(p.focus))
                    .rounded(px(6.))
                    .child(picker.search.clone()),
            )
            .child(list)
            .child(
                div()
                    .text_size(p.interface.px(11.))
                    .text_color(rgb(p.muted))
                    .child("↑↓ move · Enter choose · Esc back"),
            )
    }
}
