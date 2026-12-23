// SPDX-License-Identifier: MIT
use super::secret::button;
use super::*;
use crate::drawer::focus::reveal_picker_row;
use crate::drawer::render::forks::relation;
use crate::drawer::thread_choice::{THREADS_SHOWN, ThreadForm};
use crowbar_protocol::lever::{ThreadOffer, thread_receipt};

const SCOPE: &str = "The Agent can read it until this turn ends or you take it back.";

fn note(text: impl Into<SharedString>, ink: u32, p: Palette) -> Div {
    div()
        .flex_none()
        .w_full()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(ink))
        .child(text.into())
}

fn project_of(offer: &ThreadOffer) -> &str {
    offer.choice.project.as_deref().unwrap_or("No project")
}

fn thread_row(offer: &ThreadOffer, now: i64, chosen: bool, p: Palette) -> Stateful<Div> {
    let (title, id) = (offer.choice.title.clone(), &offer.choice.thread);
    let place = format!("{} · {}", project_of(offer), style::ago(now, offer.updated));
    let fill = style::mix(style::block_fill(p), p.text, if chosen { 0.12 } else { 0.06 });
    let line = |text: String, size: f32, ink: u32| {
        div()
            .w_full()
            .min_w_0()
            .text_ellipsis()
            .text_size(p.interface.px(size))
            .line_height(p.interface.line(18.))
            .text_color(rgb(ink))
            .child(style::clipped_text(text.clone().into(), text.into(), p))
    };
    div()
        .id(SharedString::from(format!("choose-thread:{id}")))
        .role(Role::ListBoxOption)
        .aria_label(format!("{title}, {place}"))
        .aria_selected(chosen)
        .when(chosen, StatefulInteractiveElement::aria_active_descendant)
        .relative()
        .flex_none()
        .w_full()
        .px(px(8.))
        .py(px(5.))
        .rounded(px(style::RADIUS_S))
        .border_1()
        .border_color(transparent_black())
        .when(chosen, |row| row.bg(rgb(fill)).border_color(rgb(p.focus)))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(fill)))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(question_indicator(chosen, false, p))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(line(title, style::UI, p.text))
                .child(line(
                    place,
                    style::SMALL,
                    crowbar_theme::ensure_contrast(p.muted, fill, 4.5),
                )),
        )
}

impl AgentSurface {
    fn thread_list(
        &self,
        form: &ThreadForm,
        matching: &[&ThreadOffer],
        any: bool,
        scroll: &ScrollHandle,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let now = agent::unix_now();
        let more = matching.len().saturating_sub(THREADS_SHOWN);
        let list = div()
            .id("thread-choices")
            .role(Role::ListBox)
            .aria_label("Your threads")
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.));
        if matching.is_empty() {
            let text = if any {
                "No thread matches. Try a word from its title or project."
            } else {
                "You have no other thread to choose."
            };
            return list.child(
                note(text, p.muted, p)
                    .id("no-threads")
                    .role(Role::Status)
                    .aria_label(text),
            );
        }
        matching
            .iter()
            .take(THREADS_SHOWN)
            .fold(list, |list, offer| {
                let id = offer.choice.thread.clone();
                let chosen = form.chosen.as_ref() == Some(&id);
                let row = thread_row(offer, now, chosen, p)
                    .child(self.control(format!("choose-thread:{id}"), false))
                    .when(chosen && form.reveal.replace(false), |row| {
                        row.child(reveal_picker_row(&[scroll]))
                    })
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_thread(id.clone(), cx)));
                list.child(row)
            })
            .when(more > 0, |list| {
                list.child(note(format!("{more} more. Search to find one."), p.muted, p).px(px(8.)))
            })
    }

    pub(super) fn thread_choice_panel(
        &self,
        panel: Stateful<Div>,
        together: bool,
        scroll: ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(focus) = self.decision_focus() else {
            return panel;
        };
        let ask = &focus.shown;
        let agent::PendingAskKind::Request { request, sending, .. } = &ask.kind else {
            return panel;
        };
        if ask.collapsed {
            return panel;
        }
        let short = chrome::short_display(window, p);
        let pad = px(if short { 6. } else { 12. });
        let gap = px(if short { 4. } else { 8. });
        let (Some(form), None) = (&focus.threads, sending) else {
            let message = if self.reachable {
                "Waiting for Lever to confirm your answer."
            } else {
                "Reconnecting to Lever…"
            };
            return panel.child(
                note(message, p.muted, p)
                    .id("thread-choice-status")
                    .role(Role::Status)
                    .aria_label(message)
                    .px(pad)
                    .pb(px(8.)),
            );
        };
        let offers = self.thread_offers(cx);
        let words = form.search.read(cx).text();
        let matching: Vec<_> = offers.list.iter().filter(|offer| offer.matches(words)).collect();
        let chosen = matching
            .iter()
            .find(|offer| form.chosen.as_ref() == Some(&offer.choice.thread));
        let field = div()
            .relative()
            .flex_none()
            .w_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if this.thread_choice_key(event, w, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(form.search.clone())
            .child(self.control(format!("thread-search:{}", request.id), false));
        let sent_to = chosen.filter(|offer| offer.new_recipient).map(|_| {
            let text = format!("Its text goes to {}.", offers.reader);
            let ink = crowbar_theme::ensure_contrast(p.warning(), style::block_fill(p), 4.5);
            note(text.clone(), ink, p)
                .id("thread-recipient")
                .role(Role::Status)
                .aria_label(text)
        });
        let line = p.interface.line(20.);
        let reason = note(request.title.clone(), p.text, p)
            .text_size(p.interface.px(style::BODY))
            .line_height(line)
            .id("thread-reason")
            .role(Role::Group)
            .aria_label("Why the Agent asks")
            .aria_description(request.title.clone())
            .max_h(line * if together { 3. } else { 5. })
            .overflow_y_scroll()
            .px(pad);
        let reason =
            controls::scroll_panel(reason, form.reason_scroll.clone(), line, p, Some(&form.reason)).flex_none();
        let field = field.when(together && form.reveals_search(window, cx), |field| {
            field.child(reveal_picker_row(&[&scroll]))
        });
        let head = div()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .gap(gap)
            .child(reason)
            .child(note(SCOPE, p.muted, p).px(pad))
            .child(div().flex_none().w_full().px(pad).child(field));
        let room = (window.viewport_size().height - p.grow(if together { 200. } else { 420. }))
            .clamp(p.grow(62.), p.grow(if together { 370. } else { 250. }));
        let mut body = div()
            .id("thread-choice-scroll")
            .aria_description(format!("{} {SCOPE}", request.title))
            .w_full()
            .min_h_0()
            .max_h(room)
            .overflow_y_scroll()
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(gap);
        let mut panel = panel.min_h_0();
        if together {
            body = body.child(head);
        } else {
            panel = panel.child(head.pb(gap));
        }
        body = body.child(
            self.thread_list(form, &matching, !offers.list.is_empty(), &scroll, p, cx)
                .px(pad),
        );
        panel = panel.child(request_details(body, scroll, false, p, Some(focus)));
        if let Some(line) = sent_to {
            panel = panel.child(line.px(pad).pt(px(4.)));
        }
        let mut actions = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(6.))
            .px(pad)
            .py(px(if short { 4. } else { 8. }));
        for (label, allow, enabled) in [
            ("Don’t allow", false, self.reachable),
            ("Allow", true, self.reachable && chosen.is_some()),
        ] {
            let id = format!("thread-{}:{}", if allow { "allow" } else { "refuse" }, request.id);
            let shown = Arc::clone(ask);
            let choice = button(id.clone(), label, allow, enabled, p)
                .child(self.control(id, false))
                .child(label);
            let key = if allow {
                DecisionButton::Submit
            } else {
                DecisionButton::Decline
            };
            actions = actions.child(choice.when(enabled, |button| {
                activate_once(
                    self.decision_button(button, key, cx),
                    move |this, w, cx| this.answer_thread_choice(&shown, allow, w, cx),
                    cx,
                )
            }));
        }
        panel.child(actions)
    }

    pub(in crate::drawer::render) fn thread_choice_receipt(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        request: &agent::Request,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let working = turn.state == agent::TurnState::Working;
        let receipt = thread_receipt(
            &request.wire_state(),
            request.answer.as_deref(),
            request.choice.as_deref(),
            working,
        );
        let state = &controller.state;
        let row = div()
            .id(SharedString::from(format!("thread-receipt:{}", request.id)))
            .role(Role::Group)
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(8.))
            .py(px(2.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.));
        let Some(choice) = request.choice.as_ref() else {
            return row
                .aria_label(format!("{} · {receipt}", request.title))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(p.text))
                        .child(request.title.clone()),
                )
                .child(div().flex_none().text_color(rgb(p.muted)).child(receipt));
        };
        let Some(chosen) = &choice.chosen else { return row };
        let place = format!("{} · {receipt}", chosen.project.as_deref().unwrap_or("No project"));
        let opens = state.connected() && !state.is_busy() && self.quote_send_blocker(cx).is_none();
        let (link, thread) = (format!("read-thread:{}", request.id), chosen.thread.clone());
        let open = relation(&link, format!("Thread · {}", chosen.title), opens, p)
            .child(self.thread_control(link))
            .when(opens, |link| {
                activate_button(
                    link,
                    move |this, w, cx| this.open_thread_link(thread.clone(), None, w, cx),
                    cx,
                )
            });
        let taking = request.sending.is_some();
        let back = format!("take-back:{}", request.id);
        let id = request.id.clone();
        let take_back = (choice.readable && working).then(|| {
            let label = if taking { "Taking back…" } else { "Take back" };
            let enabled = self.reachable && !taking;
            button(back.clone(), &format!("{label} {}", chosen.title), false, enabled, p)
                .flex_none()
                .child(self.thread_control(back))
                .child(label)
                .when(enabled, |button| {
                    activate_once(
                        button,
                        move |this, w, cx| {
                            this.dispatch_intent(AgentIntent::TakeBackThread(id.clone()), w, cx);
                        },
                        cx,
                    )
                })
        });
        row.aria_label(format!("{} · {place}", chosen.title))
            .child(div().w_full().child(open))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .text_color(rgb(p.muted))
                    .child(place),
            )
            .children(take_back)
    }
}
