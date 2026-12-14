// SPDX-License-Identifier: MIT

use super::*;

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let icons = self.model.read(cx).icons.clone();
        let calculation = crowbar_calc::launcher_result(&self.query);
        let is_math = calculation.is_some();
        let math_ready = matches!(calculation, Some(Ok(_)));
        let results = self.results();
        let total = results.len();
        let revision = self.results_revision;
        let selected = self.selected;
        let offset = self.offset();
        let end = (offset + PAGE_SIZE).min(total);
        let busy = self.busy;
        let menu = self.menu.clone();
        let pinned_menu = menu
            .as_ref()
            .is_some_and(|(id, _)| self.model.read(cx).dock.is_pinned(id));
        let can_pin = menu
            .as_ref()
            .is_some_and(|(id, _)| self.model.read(cx).dock.can_pin(id));
        self.input.update(cx, |input, _| input.set_palette(p.to_ui_palette()));
        div()
            .id("launcher-backdrop")
            .size_full()
            .relative()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.))
            .bg(rgba(0x080d1280))
            .font_family("Manrope")
            .text_color(rgb(p.text))
            .text_size(px(13.))
            .key_context("Launcher")
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Open, w, cx| this.open(w, cx)))
            .on_action(cx.listener(|this, _: &Close, w, cx| {
                if !this.close_menu(cx) {
                    this.close(w, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    if !this.close_menu(cx) {
                        this.close(w, cx);
                    }
                }),
            )
            .child(
                div()
                    .id("launcher-panel")
                    .on_scroll(cx.listener(move |this, event, _, cx| {
                        if this.results_revision == revision {
                            this.scroll(event, total, cx);
                        }
                    }))
                    .w(px(520.))
                    .mx(px(24.))
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_menu(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .h(px(46.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .border_b_1()
                            .border_color(rgb(p.line))
                            .child(icon("search", p.muted, 18.))
                            .child(div().flex_1().min_w_0().child(self.input.clone()))
                            .child(
                                div()
                                    .id("close-launcher")
                                    .size(px(26.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(rgb(p.surface)))
                                    .child(icon("close", p.muted, 14.))
                                    .on_click(cx.listener(|this, _, w, cx| this.close(w, cx))),
                            ),
                    )
                    .child(
                        div()
                            .py(px(6.))
                            .px(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(ROW_GAP))
                            .when_some(calculation, |d, result| {
                                let valid = result.is_ok();
                                let text = result.map_or_else(|e| e.to_string(), |v| v.to_string());
                                d.child(
                                    div()
                                        .id("math-result")
                                        .px(px(12.))
                                        .py(px(16.))
                                        .rounded(px(7.))
                                        .bg(rgb(p.surface))
                                        .border_1()
                                        .border_color(rgb(p.focus))
                                        .child(
                                            div()
                                                .font_family("IBM Plex Mono")
                                                .text_size(px(if valid { 24. } else { 13. }))
                                                .text_ellipsis()
                                                .child(text),
                                        )
                                        .child(div().mt(px(6.)).text_size(px(12.)).text_color(rgb(p.muted)).child(
                                            if valid {
                                                "Enter to copy result"
                                            } else {
                                                "Edit the expression to try again"
                                            },
                                        ))
                                        .when(valid, |d| {
                                            d.cursor_pointer()
                                                .on_click(cx.listener(|this, _, w, cx| this.open(w, cx)))
                                        }),
                                )
                            })
                            .when(total == 0 && !is_math, |d| {
                                d.child(
                                    div()
                                        .px(px(12.))
                                        .py(px(20.))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child("No applications found"),
                                        )
                                        .child(
                                            div()
                                                .mt(px(4.))
                                                .text_size(px(12.))
                                                .text_color(rgb(p.muted))
                                                .child("Try a shorter name or clear your search."),
                                        ),
                                )
                            })
                            .children(
                                results
                                    .into_iter()
                                    .enumerate()
                                    .take(end)
                                    .skip(offset)
                                    .map(|(index, app)| {
                                        let is_selected = index == selected;
                                        let menu_id = pinnable(&app).then(|| app.id.clone());
                                        div()
                                            .id(("result", index))
                                            .relative()
                                            .h(px(ROW_HEIGHT))
                                            .pl(px(10.))
                                            .pr(px(12.))
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .rounded(px(7.))
                                            .overflow_hidden()
                                            .bg(rgb(if is_selected { p.surface } else { p.canvas }))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(rgb(p.surface)))
                                            .when(is_selected, |d| {
                                                d.child(
                                                    div()
                                                        .absolute()
                                                        .left_0()
                                                        .top(px(6.))
                                                        .bottom(px(6.))
                                                        .w(px(2.))
                                                        .rounded_full()
                                                        .bg(rgb(p.focus)),
                                                )
                                            })
                                            .child(div().size(px(28.)).flex().items_center().justify_center().child(
                                                app_icon(
                                                    &app,
                                                    &icons,
                                                    if is_selected { p.focus } else { p.muted },
                                                    20.,
                                                ),
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .justify_center()
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .line_height(px(17.))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(p.text))
                                                            .text_ellipsis()
                                                            .child(app.name),
                                                    )
                                                    .when(!app.description.is_empty(), |d| {
                                                        d.child(
                                                            div()
                                                                .text_size(px(11.5))
                                                                .line_height(px(15.))
                                                                .text_color(rgb(p.muted))
                                                                .text_ellipsis()
                                                                .child(app.description),
                                                        )
                                                    }),
                                            )
                                            .when(is_selected, |d| d.child(icon("arrow", p.focus, 15.)))
                                            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                                if this.results_revision == revision
                                                    && this.offset() == offset
                                                    && this.selected != index
                                                {
                                                    this.selected = index;
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                if this.results_revision == revision && this.offset() == offset {
                                                    this.selected = index;
                                                    this.open(w, cx);
                                                }
                                            }))
                                            .when_some(menu_id, |d, id| {
                                                d.on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                                    if this.results_revision == revision
                                                        && this.offset() == offset
                                                        && event.is_right_click()
                                                    {
                                                        this.selected = index;
                                                        this.menu = Some((id.clone(), event.position()));
                                                        cx.notify();
                                                    }
                                                }))
                                            })
                                    }),
                            ),
                    )
                    .when(self.error.is_some(), |d| {
                        d.child(
                            div()
                                .px(px(16.))
                                .py(px(6.))
                                .text_size(px(11.5))
                                .text_color(rgb(p.text))
                                .child(self.error.clone().unwrap_or_default()),
                        )
                    })
                    .child(
                        div()
                            .h(px(34.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_t_1()
                            .border_color(rgb(p.line))
                            .text_size(px(11.))
                            .text_color(rgb(p.muted))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(if busy {
                                        "Opening application…".into()
                                    } else if is_math {
                                        "Calculator".into()
                                    } else if total > PAGE_SIZE {
                                        format!("{}–{} of {total}", offset + 1, end)
                                    } else if total == 1 {
                                        "1 application".into()
                                    } else {
                                        format!("{total} applications")
                                    })
                                    .when(total > PAGE_SIZE, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .id("previous-page")
                                                        .cursor_pointer()
                                                        .px(px(4.))
                                                        .py(px(2.))
                                                        .rounded(px(4.))
                                                        .hover(move |s| s.bg(rgb(p.surface)))
                                                        .child("Prev")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if this.results_revision == revision {
                                                                this.page(false, total, cx);
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    div()
                                                        .id("next-page")
                                                        .cursor_pointer()
                                                        .px(px(4.))
                                                        .py(px(2.))
                                                        .rounded(px(4.))
                                                        .hover(move |s| s.bg(rgb(p.surface)))
                                                        .child("Next")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if this.results_revision == revision {
                                                                this.page(true, total, cx);
                                                            }
                                                        })),
                                                ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .when(!is_math, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .child(palette_keycap("↑ ↓", p))
                                                .child("choose"),
                                        )
                                    })
                                    .when(!is_math || math_ready, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .child(palette_keycap("Enter", p))
                                                .child(if is_math { "copy" } else { "open" }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .child(palette_keycap("Esc", p))
                                            .child("close"),
                                    ),
                            ),
                    ),
            )
            .when_some(menu, |d, (id, at)| {
                d.child(self.render_menu(id, at, pinned_menu, can_pin, p, cx))
            })
    }
}

impl Launcher {
    fn render_menu(
        &self,
        id: String,
        at: Point<Pixels>,
        pinned: bool,
        can_pin: bool,
        p: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = if pinned { "Remove from Dock" } else { "Keep in Dock" };
        let enabled = pinned || can_pin;
        div()
            .id("launcher-menu")
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(px(184.))
            .p(px(5.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_size(px(12.5))
            .text_color(rgb(p.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("launcher-menu-pin")
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(rgb(p.surface))))
                    .when(!enabled, |d| d.text_color(rgb(p.muted)))
                    .child(if enabled { label } else { "The dock is full" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !enabled {
                            return;
                        }
                        log::info!("SHELL launcher {label} app={id}");
                        this.menu = None;
                        if pinned {
                            unpin_app(&this.model, &id, cx);
                        } else {
                            pin_app(&this.model, &id, cx);
                        }
                        cx.notify();
                    })),
            )
    }
}
