// SPDX-License-Identifier: MIT
use super::*;
use std::{cell::Cell, sync::Arc};

const ROW_HEIGHT: f32 = 30.;

fn clipped(value: &str, p: Palette) -> InteractiveText {
    let text = SharedString::from(value.to_owned());
    style::clipped_text(text.clone(), text, p)
}

fn count(menu: &Menu) -> String {
    let noun = match menu.kind {
        MenuKind::Commands if menu.title.is_none() => "commands",
        MenuKind::Models => "models",
        _ => "choices",
    };
    format!("{} {noun}", menu.items.len())
}

fn scroll_column(rows: impl IntoElement, scroll: ScrollHandle, p: Palette) -> Div {
    div()
        .relative()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .child(rows)
        .child(controls::overflow(scroll, p.elevated(), p, false))
}

struct Choices {
    menu: Arc<Menu>,
    highlight: usize,
    summarize: bool,
    wrap_targets: bool,
    palette: Palette,
}

impl Choices {
    fn variable_height(&self) -> bool {
        self.wrap_targets && self.menu.items.len() <= LIST_ROWS
    }

    fn row(&self, at: usize, surface: &AgentSurface, cx: &Context<AgentSurface>) -> Stateful<Div> {
        let p = self.palette;
        let item = &self.menu.items[at];
        let detail = item.refusal.as_ref().unwrap_or(&item.detail);
        let refused = item.refusal.is_some();
        let label = match &item.take {
            agent::slash::Take::Run(Run::PickDelegate { delegate, .. }) => format!("{} · {detail}", delegate.label()),
            _ => item.label.clone(),
        };
        let explanation = match &item.take {
            agent::slash::Take::Refuse(why) => why,
            _ if refused => detail,
            _ => item.explanation.as_ref().unwrap_or(detail),
        };
        let on = at == self.highlight;
        let modes = matches!(self.menu.kind, MenuKind::Modes | MenuKind::DefaultModes);
        let commands = self.menu.kind == MenuKind::Commands;
        let targets = self.menu.kind == MenuKind::Targets;
        let delegate = targets && !matches!(item.take, agent::slash::Take::Run(Run::ReferenceFiles { .. }));
        let summarize = self.summarize || targets;
        div()
            .id(SharedString::from(item.id.clone()))
            .role(Role::Button)
            .aria_label(label)
            .aria_description(explanation.clone())
            .aria_disabled(refused)
            .relative()
            .flex_none()
            .w_full()
            .when(!modes && !delegate, |r| r.h(p.grow(ROW_HEIGHT)))
            .when(modes, |r| {
                r.min_h(p.grow(ROW_HEIGHT)).py(px(4.)).aria_toggled(if item.current {
                    Toggled::True
                } else {
                    Toggled::False
                })
            })
            .pl(px(8.))
            .pr(px(if modes && !summarize { 8. } else { 14. }))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(delegate, |r| {
                r.flex_wrap().gap_y_0().py(p.grow(4.)).when_else(
                    self.variable_height(),
                    |r| r.min_h(p.grow(48.)),
                    |r| r.h(p.grow(if self.wrap_targets { 64. } else { 48. })),
                )
            })
            .rounded(px(6.))
            .when(on, |r| {
                r.bg(rgb(p.surface)).child(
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
            .when(matches!(item.take, agent::slash::Take::Run(Run::TeamBack)), |r| {
                r.child(icon("chevron-left", p.muted, 14.).flex_none())
            })
            .when(!refused, Styled::cursor_pointer)
            .when(explanation != detail || targets, |r| {
                let why = explanation.clone();
                r.tooltip(move |_, cx| cx.new(|_| style::Tip::new(why.clone(), p)).into())
            })
            .child(
                div()
                    .flex_none()
                    .when(commands, |d| {
                        d.min_w(p.grow(100.))
                            .font(literal_font(p.mono))
                            .text_size(p.mono.px(style::SMALL))
                    })
                    .when(!commands, |d| d.text_size(p.interface.px(style::UI)))
                    .when(modes && !summarize, |d| d.w(p.grow(88.)))
                    .when(summarize, |d| d.flex_1().min_w_0())
                    .when(delegate, |d| d.min_w(px(1.)))
                    .text_color(rgb(if refused { p.muted } else { p.text }))
                    .when_else(
                        modes,
                        |d| d.child(item.label.clone()),
                        |d| {
                            d.flex_shrink_1()
                                .truncate()
                                .when(!summarize && !detail.is_empty(), |d| d.max_w(relative(0.65)))
                                .child(clipped(&item.label, p))
                        },
                    ),
            )
            .when(!summarize, |row| {
                row.child(div().flex_1().min_w_0().text_color(rgb(p.muted)).when_else(
                    modes,
                    |d| {
                        d.text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(17.))
                            .child(detail.clone())
                    },
                    |d| {
                        d.text_size(p.interface.px(style::SMALL))
                            .truncate()
                            .child(clipped(detail, p))
                    },
                ))
            })
            .when_some(item.tag.as_deref(), |r, tag| {
                r.child(
                    div()
                        .flex_none()
                        .max_w(relative(0.27))
                        .truncate()
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(clipped(tag, p)),
                )
            })
            .when(item.current, |r| {
                r.child(div().flex_none().child(icon("check", p.focus, 14.)))
            })
            .when(delegate, |r| {
                let mismatch = item.access_mismatch.filter(|_| !refused);
                let ink = if mismatch.is_some_and(|access| !access.limited()) {
                    crowbar_theme::ensure_contrast(p.warning(), if on { p.surface } else { p.elevated() }, 4.5)
                } else {
                    p.muted
                };
                r.child(
                    div()
                        .flex_none()
                        .w_full()
                        .debug_selector(move || format!("target-detail:{at}"))
                        .flex()
                        .items_start()
                        .gap(px(5.))
                        .text_size(p.interface.px(style::META))
                        .line_height(p.interface.line(16.))
                        .text_color(rgb(ink))
                        .when_some(mismatch, |d, access| {
                            let (kind, glyph) = if access.limited() {
                                ("limited", p.icon(crowbar_ui::Icon::Lock, ink, 14.))
                            } else {
                                ("warning", icon("alert", ink, 14.))
                            };
                            d.child(
                                div()
                                    .debug_selector(move || format!("target-access-{kind}:{at}"))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .h(p.interface.line(16.))
                                    .child(glyph),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when_else(self.wrap_targets, |d| d.line_clamp(2), Styled::truncate)
                                .child(style::clipped_text(
                                    detail.clone().into(),
                                    explanation.clone().into(),
                                    p,
                                )),
                        ),
                )
            })
            .child(surface.visible_control(item.id.clone()))
            .on_mouse_move(cx.listener(move |this, _, w, cx| {
                this.dispatch_intent(AgentIntent::HoverMenuRow(at), w, cx);
            }))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.dispatch_intent(AgentIntent::ClickMenuRow(at), w, cx);
            }))
    }
}

impl AgentSurface {
    fn menu_review_request(
        &self,
        shown: &Arc<agent::PendingAskSnapshot>,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let shown = shown.clone();
        let ink = crowbar_theme::ensure_contrast(p.warning(), style::hover_fill(p), 4.5);
        let button = div()
            .id("menu-review-request")
            .role(Role::Button)
            .aria_label("Review waiting request")
            .aria_description("Close the list without answering the request")
            .tab_index(0)
            .relative()
            .flex_none()
            .h(p.grow(26.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(7.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .text_color(rgb(ink))
            .text_size(p.interface.px(style::SMALL))
            .child(div().flex_1().min_w_0().truncate().child("Request waiting"))
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).child("Review"))
            .child(p.icon(crowbar_ui::Icon::ArrowDown, ink, 13.))
            .child(tracked(&self.frame, "menu-review-request".into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default());
        activate_once(
            button,
            move |this, w, cx| {
                let agent = &this.model.read(cx).agent;
                if this.reachable
                    && this.answering_thread(&shown.link.thread, cx)
                    && agent.menu().is_some()
                    && agent.pending_ask().is_some_and(|ask| shown.same_request(&ask))
                {
                    this.dispatch_intent(AgentIntent::Dismiss, w, cx);
                    if let Some(ask) = this.answering_ask(&shown.link.thread, cx) {
                        if ask.collapsed {
                            this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
                        }
                        this.focus_request(w, cx);
                    }
                }
            },
            cx,
        )
    }

    pub(in super::super) fn list_panel(
        &self,
        controller: &AgentRenderSnapshot,
        menu: &Arc<Menu>,
        column: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let highlight = controller.highlight.min(menu.items.len().saturating_sub(1));
        let modes = matches!(menu.kind, MenuKind::Modes | MenuKind::DefaultModes);
        let short = style::shorter_than(window, 560., p);
        let compact = chrome::short_display(window, p);
        let state = &controller.state;
        let waiting = controller.pending_ask.as_ref().filter(|ask| {
            matches!(
                ask.kind,
                agent::PendingAskKind::Request { sending: None, .. }
                    | agent::PendingAskKind::Share { sending: None, .. }
            )
        });
        let summarize = modes && (short || state.configured_access(state.active_instance()));
        let narrow = column < f32::from(p.grow(400.));
        let narrow_targets = menu.kind == MenuKind::Targets && narrow;
        let choices = Choices {
            menu: menu.clone(),
            highlight,
            summarize,
            wrap_targets: narrow_targets,
            palette: p,
        };
        let scrolling = window.use_state(cx, |_, _| {
            (
                UniformListScrollHandle::new(),
                ScrollHandle::new(),
                Cell::new(None),
                Rc::new(Cell::new(false)),
            )
        });
        let (items, providers, previous, requested) = scrolling.read(cx);
        let identity = (
            window.viewport_size(),
            waiting.is_some(),
            menu.kind,
            menu.provider.clone(),
            menu.items.len(),
            highlight,
            menu.items.get(highlight).map(|item| item.id.clone()),
        );
        let requested_reveal = requested.take();
        let reveal = previous.replace(Some(identity.clone())).as_ref() != Some(&identity) || requested_reveal;
        self.frame.borrow_mut().menu_choice = menu
            .items
            .get(highlight)
            .map(|item| (item.id.clone(), requested.clone()));
        let providers = providers.clone();
        let scroll = items.0.borrow().base_handle.clone();
        let files = menu
            .items
            .first()
            .is_some_and(|item| matches!(&item.take, agent::slash::Take::Run(Run::ReferenceFiles { .. })));
        let first_scrollable = usize::from(files);
        let file_row = files.then(|| choices.row(0, self, cx));
        let rows = if modes || choices.variable_height() {
            let rows = div()
                .id("command-rows")
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .children((first_scrollable..menu.items.len()).map(|at| {
                    choices.row(at, self, cx).when(reveal && at == highlight, |row| {
                        row.child(reveal_picker_row(&[&scroll]))
                    })
                }));
            scroll_column(rows, scroll, p)
        } else {
            if reveal && highlight >= first_scrollable {
                items.scroll_to_item(highlight - first_scrollable, ScrollStrategy::Nearest);
            }
            let rows = uniform_list(
                "command-choices",
                menu.items.len() - first_scrollable,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|at| choices.row(at + first_scrollable, this, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .with_sizing_behavior(ListSizingBehavior::Infer)
            .track_scroll(items)
            .min_h_0()
            .w_full();
            scroll_column(rows, scroll, p)
        };
        let mut body = div()
            .w_full()
            .min_h_0()
            .max_h(p.grow(ROW_HEIGHT) * LIST_ROWS as f32)
            .flex()
            .gap(px(6.));
        if !menu.rail.is_empty() {
            let mut rail = div()
                .id("command-providers")
                .w_full()
                .flex()
                .flex_col()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&providers);
            for provider in &menu.rail {
                let on = Some(&provider.id) == menu.provider.as_ref();
                let id = format!("provider:{}", provider.id);
                let pick = provider.id.clone();
                rail = rail.child(
                    div()
                        .id(SharedString::from(id.clone()))
                        .relative()
                        .flex_none()
                        .role(Role::Button)
                        .aria_label(provider.name.clone())
                        .aria_toggled(if on { Toggled::True } else { Toggled::False })
                        .w_full()
                        .h(p.grow(ROW_HEIGHT))
                        .pl(px(8.))
                        .pr(px(14.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(p.interface.px(style::SMALL))
                        .when(on, |r| {
                            r.bg(rgb(p.surface))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                        })
                        .when(!on, |r| {
                            r.text_color(rgb(p.muted)).hover(move |s| s.text_color(rgb(p.text)))
                        })
                        .child(div().w_full().truncate().child(clipped(&provider.name, p)))
                        .child(self.visible_control(id))
                        .when(on && reveal, |r| r.child(reveal_picker_row(&[&providers])))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::SelectProvider(pick.clone()), w, cx);
                        })),
                );
            }
            body = body.child(scroll_column(rail, providers, p).flex_none().w(p.grow(108.)));
        }

        body = body.child(rows.flex_1());
        let narrow_commands = (menu.kind == MenuKind::Commands || menu.inline.is_some()) && narrow;
        let show_count = !narrow_targets && !narrow_commands && menu.items.len() > LIST_ROWS;
        let resolves_drawer = menu.enter_sends && agent::slash::is_drawer_command(controller.draft.trim_end());
        let team_step = matches!(
            menu.items.last().map(|item| &item.take),
            Some(agent::slash::Take::Run(Run::TeamBack))
        );
        let keys: &[&str] = match menu.items.get(highlight).map(|item| &item.take) {
            Some(agent::slash::Take::Unavailable) if resolves_drawer && menu.takes_arrows() => &["↑↓ move  Esc close"],
            Some(agent::slash::Take::Refuse(_)) if resolves_drawer && menu.takes_arrows() => {
                &["↑↓ move  Tab details", "Esc close"]
            }
            Some(_) if resolves_drawer && menu.takes_arrows() => &["↑↓ move  Tab pick", "Esc close"],
            None | Some(agent::slash::Take::Unavailable) if resolves_drawer => &["Esc close"],
            Some(agent::slash::Take::Refuse(_)) if resolves_drawer => &["Tab details  Esc close"],
            Some(_) if resolves_drawer => &["Tab pick  Esc close"],
            Some(agent::slash::Take::Unavailable) if menu.caret_only && menu.enter_sends => &["Enter send  Esc close"],
            Some(agent::slash::Take::Refuse(_)) if menu.caret_only && menu.enter_sends => {
                &["Tab details", "Enter send  Esc close"]
            }
            Some(_) if menu.caret_only && menu.enter_sends => &["Tab pick", "Enter send  Esc close"],
            Some(agent::slash::Take::Unavailable) if menu.caret_only => &["Esc close"],
            Some(agent::slash::Take::Refuse(_)) if menu.caret_only => &["Enter details  Esc close"],
            Some(_) if menu.caret_only => &["Enter pick  Esc close"],
            Some(agent::slash::Take::Unavailable) if menu.enter_sends => &["↑↓ move", "Enter send  Esc close"],
            Some(agent::slash::Take::Refuse(_)) if menu.enter_sends => {
                &["↑↓ move  Tab details", "Enter send  Esc close"]
            }
            Some(_) if menu.enter_sends => &["↑↓ move  Tab pick", "Enter send  Esc close"],
            None if menu.enter_sends => &["Enter send  Esc close"],
            None if menu.empty_completion(&controller.draft) => &["Esc close and keep text"],
            Some(agent::slash::Take::Refuse(_)) if team_step => &["↑↓  Enter info  Esc back"],
            Some(agent::slash::Take::Run(Run::TeamBack)) => &["↑↓  Enter or Esc back"],
            Some(_) if team_step => &["↑↓  Enter pick  Esc back"],
            Some(agent::slash::Take::Run(_)) if narrow_targets => &["↑↓  Enter pick  Esc close"],
            Some(agent::slash::Take::Refuse(_)) if narrow_targets => &["↑↓  Enter info  Esc close"],
            Some(agent::slash::Take::Refuse(_)) if narrow_commands => &["↑↓ move", "Enter details  Esc close"],
            Some(agent::slash::Take::Refuse(_)) => &["↑↓ move  Enter details  Esc close"],
            Some(agent::slash::Take::Unavailable) if narrow_commands => &["↑↓ move", "Esc close"],
            Some(agent::slash::Take::Unavailable) if menu.rail.is_empty() => &["↑↓ move  Esc close"],
            Some(agent::slash::Take::Unavailable) => &["↑↓ move  ←→ provider  Esc close"],
            _ if narrow_commands && !menu.rail.is_empty() => &["↑↓ move  ←→ provider", "Enter pick  Esc close"],
            _ if narrow_commands => &["↑↓ move", "Enter pick  Esc close"],
            _ if menu.rail.is_empty() => &["↑↓ move  Enter pick  Esc close"],
            _ => &["↑↓ move  ←→ provider  Enter pick  Esc close"],
        };
        div()
            .w_full()
            .when(modes, |d| d.debug_selector(|| "mode-options".into()))
            .min_h_0()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(4.))
            .when_some(waiting, |d, ask| d.child(self.menu_review_request(ask, p, cx)))
            .when_some(menu.title.clone().filter(|_| !compact), |d, title| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .pt(px(2.))
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(title),
                )
            })
            .when(
                !compact
                    && menu.kind == MenuKind::Targets
                    && menu.items.iter().any(|item| item.access_mismatch.is_some()),
                |d| {
                    let parent = agent::mode_name(state.delegate_parent_mode(), state.modes());
                    let label = format!("Parent access · {parent}");
                    d.child(
                        div()
                            .id("delegate-parent-access")
                            .role(Role::Label)
                            .aria_label(label.clone())
                            .flex_none()
                            .px(px(8.))
                            .text_size(p.interface.px(style::META))
                            .text_color(rgb(p.muted))
                            .child(label),
                    )
                },
            )
            .child(body)
            .when_some(menu.note.clone(), |d, note| {
                d.child(
                    div()
                        .id("command-note")
                        .role(Role::Label)
                        .aria_label(note.clone())
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(18.))
                        .text_color(rgb(p.muted))
                        .child(note),
                )
            })
            .children(file_row)
            .when(summarize, |d| {
                d.when_some(menu.items.get(highlight), |d, item| {
                    d.child(mode_explanation(
                        item.refusal.as_ref().unwrap_or(&item.detail).clone(),
                        p,
                    ))
                })
            })
            .when(menu.kind == MenuKind::Models, |d| {
                let free = menu
                    .free_models_instance
                    .as_deref()
                    .and_then(|id| controller.state.free_models_instance(id));
                let switch = free.map(|inst| {
                    picker_action(
                        free_models_switch("model-picker-free-models", inst, controller.state.instances(), p)
                            .child(tracked(&self.frame, "toggle-free-models".into(), false)),
                        AgentIntent::ModelPickerFreeModels {
                            instance: inst.config.id.clone(),
                            enabled: !inst.config.free_hosted_models,
                        },
                        cx,
                    )
                });
                let settings = picker_action(
                    settings_control("model-picker-settings", "Lever Settings", switch.is_some(), column, p)
                        .child(tracked(&self.frame, "picker-settings".into(), false)),
                    AgentIntent::Pick(Run::Settings),
                    cx,
                );
                d.child(model_sources(switch, settings, p).flex_none().px(px(2.)).pt(px(4.)))
            })
            .when(!compact, |d| {
                d.child(
                    div()
                        .flex_none()
                        .mx(px(2.))
                        .px(px(6.))
                        .pt(px(6.))
                        .pb(px(1.))
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::META))
                        .text_color(rgb(p.muted))
                        .flex()
                        .justify_between()
                        .gap(px(4.))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .when_else(narrow_commands, Styled::flex_col, Styled::flex_wrap)
                                .gap_x(px(12.))
                                .gap_y(px(2.))
                                .children(keys.iter().enumerate().map(|(at, &hint)| {
                                    div()
                                        .id(("command-keys", at))
                                        .role(Role::Label)
                                        .aria_label(hint)
                                        .min_w_0()
                                        .truncate()
                                        .child(hint)
                                })),
                        )
                        .when(show_count, |d| {
                            let count = count(menu);
                            d.child(
                                div()
                                    .id("command-count")
                                    .role(Role::Label)
                                    .aria_label(count.clone())
                                    .flex_none()
                                    .child(count),
                            )
                        }),
                )
            })
    }
}
