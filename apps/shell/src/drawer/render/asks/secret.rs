// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::focus::reveal_labeled_input;
use crowbar_protocol::launcher::web_url_host;

pub(super) fn status(req: &agent::Request, view: &agent::RequestView) -> String {
    match view {
        agent::RequestView::Answered(status) => status.clone(),
        agent::RequestView::Withdrawn => crowbar_protocol::lever::SecretRequest::receipt(req.answer.as_deref()).into(),
        agent::RequestView::Waiting => "Waiting for you".into(),
        agent::RequestView::Sending(_) => "Sending…".into(),
    }
}

pub(super) fn receipt(req: &agent::Request, view: &agent::RequestView, p: Palette) -> Stateful<Div> {
    receipt_saying(req, status(req, view), p)
}

pub(super) fn receipt_saying(req: &agent::Request, status: String, p: Palette) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("private-receipt:{}", req.id)))
        .role(Role::Group)
        .aria_label(format!("{} · {status}", req.title))
        .w_full()
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(4.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(p.text))
                .child(req.title.clone()),
        )
        .child(div().flex_none().text_color(rgb(p.muted)).child(status))
}

pub(super) fn button(id: String, label: &str, primary: bool, enabled: bool, p: Palette) -> Stateful<Div> {
    controls::button_frame(
        SharedString::from(id).into(),
        label.to_owned().into(),
        enabled,
        controls::button_colors(p, primary),
        primary,
        p,
    )
    .justify_center()
    .gap(px(6.))
    .when(enabled, |d| {
        d.hover(move |s| {
            let s = s.underline();
            if primary {
                s
            } else {
                s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.06)))
            }
        })
    })
}

impl AgentSurface {
    pub(super) fn private_panel(
        &self,
        panel: Stateful<Div>,
        scroll_scope: bool,
        scroll: ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(focus) = self.decision_focus() else {
            return panel;
        };
        let ask = &focus.shown;
        if ask.collapsed {
            return panel;
        }
        let short = chrome::short_display(window, p);
        let pad = if short { 6. } else { 12. };
        let (Some(secret), Some(form)) = (ask.private_request(), focus.secret.as_ref()) else {
            let message = match &ask.kind {
                _ if !self.reachable => "Fields cleared. Reconnecting to Lever…",
                agent::PendingAskKind::Request { sending: Some(_), .. } => "Waiting for Lever to confirm your answer.",
                _ => return panel,
            };
            return panel.child(
                div()
                    .id("secret-status")
                    .role(Role::Status)
                    .aria_label(message)
                    .w_full()
                    .px(px(pad))
                    .pb(px(4.))
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.muted))
                    .child(message),
            );
        };
        let lifetime = match secret.ttl_seconds {
            3600 => "1 hour".to_owned(),
            seconds if seconds.is_multiple_of(3600) => format!("{} hours", seconds / 3600),
            seconds => agent::format_elapsed(i64::try_from(seconds).unwrap_or(i64::MAX)),
        };
        let closes = crate::drawer::waits::wait_when(
            secret.expires_at,
            chrono::Local::now().date_naive(),
            crowbar_ui::time_format::current(cx),
        );
        let scope = format!(
            "This request closes {closes}. Lever sends the Agent paths to temporary files. Other apps on your account can read the files for up to {lifetime}."
        );
        let gap = px(if short { 4. } else { 8. });
        let scope_line = div()
            .flex_none()
            .w_full()
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .line_height(p.interface.line(18.))
            .child(scope.clone());
        let space_for_header_and_controls = p.grow(290.);
        let field_height =
            (window.viewport_size().height - space_for_header_and_controls).clamp(p.grow(62.), p.grow(370.));
        let mut body = div()
            .id("private-input-scroll")
            .aria_description(format!("{} · {scope}", secret.reason))
            .w_full()
            .min_h_0()
            .max_h(field_height)
            .overflow_y_scroll()
            .px(px(pad))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(gap);
        let panel = if scroll_scope {
            body = body.child(scope_line);
            panel
        } else {
            panel.child(scope_line.px(px(pad)).pb(gap))
        };
        body = body.child(
            div()
                .flex_none()
                .w_full()
                .text_size(p.interface.px(style::BODY))
                .text_color(rgb(p.text))
                .line_height(p.interface.line(20.))
                .child(secret.reason.clone()),
        );
        if let Some(host) = secret.url.as_deref().and_then(web_url_host) {
            let message = "Could not open the link in your browser.";
            let (action, glyph) = if form.link_failed {
                let ink = crowbar_theme::ensure_contrast(p.danger(), style::block_fill(p), 4.5);
                ("Retry", icon("alert", ink, 14.))
            } else {
                ("Open", icon("link", p.text, 14.))
            };
            let label = format!("{action} {host}");
            let request = ask.link.request.clone();
            let id = format!("secret-open:{request}");
            let open = button(id.clone(), &label, false, true, p)
                .max_w_full()
                .when(form.link_failed, |d| d.aria_description(message))
                .tooltip({
                    let tip = if form.link_failed {
                        format!("{message} {label}")
                    } else {
                        label
                    };
                    move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into()
                })
                .child(self.control(id, false))
                .child(glyph.flex_none())
                .child(div().flex_none().child(action))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis_start()
                        .child(host.to_owned()),
                );
            let open = self.scrolling_decision_button(open, DecisionButton::OpenLink, &scroll, window, cx);
            let row = div()
                .id("secret-link-row")
                .flex()
                .flex_none()
                .when(form.link_failed, |d| d.role(Role::Alert).aria_label(message));
            body = body.child(row.child(activate_once(
                open,
                move |this, w, cx| {
                    this.dispatch_intent(AgentIntent::OpenSecretUrl(request.clone()), w, cx);
                },
                cx,
            )));
        }
        let reveal = form.field_to_reveal(window, cx);
        for (index, (field, input)) in secret.fields.iter().zip(&form.inputs).enumerate() {
            let label = if field.optional {
                format!("{} (optional)", field.label)
            } else {
                field.label.clone()
            };
            let mut row = div().flex().items_center().gap(px(4.)).w_full().child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(input.clone())
                    .child(self.control(format!("secret-field:{}:{index}", ask.link.request), false)),
            );
            if field.secret {
                let masked = input.read(cx).is_masked();
                let id = format!("secret-reveal:{}:{index}", ask.link.request);
                let tip = format!("{} {}", if masked { "Show" } else { "Hide" }, field.label);
                let toggle = button(id.clone(), &format!("Show {}", field.label), false, true, p)
                    .flex_none()
                    .size(p.grow(34.))
                    .px_0()
                    .aria_toggled(if masked { Toggled::False } else { Toggled::True })
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    .child(self.control(id, false))
                    .child(icon(if masked { "eye" } else { "eye-off" }, p.text, 17.));
                let toggle = self.scrolling_decision_button(toggle, DecisionButton::Reveal(index), &scroll, window, cx);
                let shown = ask.clone();
                row = row.child(activate_once(
                    toggle,
                    move |this, _, cx| {
                        if let Some(focus) = this.decision_focus()
                            && focus.shown.same_request(&shown)
                            && let Some(input) = focus.secret.as_ref().and_then(|form| form.inputs.get(index))
                        {
                            input.update(cx, |input, cx| input.set_masked(!input.is_masked(), cx));
                            cx.notify();
                        }
                    },
                    cx,
                ));
            }
            body = body.child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when(reveal == Some(index), |d| d.child(reveal_labeled_input(&scroll)))
                    .child(
                        div()
                            .text_size(p.interface.px(style::SMALL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .line_height(p.interface.line(18.))
                            .child(label),
                    )
                    .child(row),
            );
        }
        let complete = form.complete(secret, cx);
        let mut actions = div()
            .w_full()
            .flex_none()
            .flex()
            .justify_end()
            .items_center()
            .gap(px(6.))
            .px(px(pad))
            .py(px(if short { 4. } else { 8. }))
            .when(chrome::tiny_display(window, p), gpui::Styled::py_0);
        for (label, submit, enabled) in [("Decline", false, true), ("Submit", true, complete)] {
            let id = format!("secret-{}:{}", label.to_lowercase(), ask.link.request);
            let shown = ask.clone();
            let choice = button(id.clone(), label, submit, enabled, p)
                .child(self.control(id, false))
                .child(label);
            actions = actions.child(choice.when(enabled, |button| {
                let key = if submit {
                    DecisionButton::Submit
                } else {
                    DecisionButton::Decline
                };
                activate_once(
                    self.decision_button(button, key, cx),
                    move |this, w, cx| {
                        this.answer_private(&shown, submit, w, cx);
                    },
                    cx,
                )
            }));
        }
        panel
            .min_h_0()
            .child(request_details(body, scroll, false, p, Some(focus)))
            .child(actions)
    }
}
