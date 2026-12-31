// SPDX-License-Identifier: MIT
use super::{
    quotes::{TRAY_INSET, tray_height, tray_stack},
    tray::Tray,
    turn::field_fill,
    *,
};
use crowbar_protocol::lever::{SavedChoice, TurnDelegate};

const TRAY_LEAST: f32 = 34.;

pub(super) fn has_material(controller: &AgentRenderSnapshot) -> bool {
    !controller.staged_images.is_empty()
        || controller.staged_goal.is_some()
        || !controller.staged_documents.is_empty()
        || !controller.staged_secrets.is_empty()
        || controller.staged_delegate.is_some()
        || controller.attachment_notice.is_some()
        || !controller.staged_quotes.is_empty()
        || controller.removed_quotes > 0
        || controller.draft_save_failed
}

fn lists_threads(controller: &AgentRenderSnapshot) -> bool {
    let ask = controller.pending_ask.as_ref();
    ask.is_some_and(|ask| ask.needs_height())
}

fn compact_limit(controller: &AgentRenderSnapshot, height: f32, p: Palette) -> f32 {
    let grown = |designed: f32| f32::from(p.grow(designed));
    let kept = grown(if lists_threads(controller) { 480. } else { 320. });
    (height - kept).clamp(grown(TRAY_LEAST), grown(100.))
}

fn beside_tray(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> Pixels {
    let height = window.viewport_size().height;
    let asking = controller.pending_ask.as_ref();
    let tray =
        if has_material(controller) && asking.is_some_and(|a| !matches!(a.kind, agent::PendingAskKind::Question(_))) {
            px(compact_limit(controller, height.into(), p) + 6.)
        } else {
            px(0.)
        };
    height - tray
}

pub(super) fn room_for_notice(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> bool {
    decisions::visited_request(controller).is_some()
        || lists_threads(controller) && beside_tray(controller, window, p) >= p.grow(308.)
        || controller.pending_question.is_some()
            && controller.pending_ask.is_some()
            && asks::compact_question(beside_tray(controller, window, p), p)
}

pub(super) fn decision_notice_height(window: &Window, p: Palette) -> Pixels {
    p.interface.line(if window.viewport_size().height < p.grow(180.) {
        18.
    } else {
        36.
    })
}

pub(super) fn decision_height(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> Pixels {
    decision_area(controller, window, p) - decisions::request_space(controller, window, p)
}

pub(super) fn decision_area(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> Pixels {
    let height = beside_tray(controller, window, p);
    if room_for_notice(controller, window, p) && thread_notice(controller).is_some() {
        height - decision_notice_height(window, p)
    } else {
        height
    }
}

impl Tray<'_, '_> {
    fn remove(&mut self, id: String, label: String, intent: AgentIntent) -> Stateful<Div> {
        let p = self.palette;
        let clear = intent == AgentIntent::ClearAttachments;
        self.action(id, label.clone(), move |this, w, cx| {
            this.dispatch_intent(intent.clone(), w, cx);
            this.focus_composer(w, cx);
        })
        .flex_none()
        .justify_center()
        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into())
        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
        .when_else(
            clear,
            |b| {
                b.h(p.grow(26.))
                    .px(px(6.))
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.text))
            },
            |b| b.size(px(26.)).child(icon("close", p.muted, 12.)),
        )
    }

    fn goal(&mut self, goal: &agent::controller::StagedGoal) -> Div {
        let p = self.palette;
        let target = goal.work.goal.clone();
        let label = format!("Goal · Revision {} · {}", goal.work.expected_revision, goal.title);
        let open = self
            .action("staged-goal".into(), label.clone(), move |this, w, cx| {
                this.action(
                    ThreadAction::Goal(agent::controller::GoalAction::View(target.clone())),
                    w,
                    cx,
                );
            })
            .role(Role::Link)
            .aria_description("Open this goal. Stop goal covers the whole message and its attached work.")
            .flex_1()
            .min_w_0()
            .px(px(5.))
            .min_h(p.grow(26.))
            .text_color(rgb(p.focus))
            .text_size(p.interface.px(style::SMALL))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .child(div().flex_1().min_w_0().truncate().child(style::clipped_text(
                label.clone().into(),
                label.into(),
                p,
            )));
        div()
            .flex_none()
            .w_full()
            .min_w_0()
            .p(px(3.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(style::mix(p.surface, p.focus, 0.12)))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(open)
            .child(self.remove(
                "remove-staged-goal".into(),
                "Remove goal target".into(),
                AgentIntent::RemoveStagedGoal,
            ))
    }

    fn secret(&mut self, secret: &agent::controller::StagedSecret) -> Stateful<Div> {
        let p = self.palette;
        let name = secret.name.clone();
        let label = if secret.missing {
            format!("{name} · Add again")
        } else {
            format!("Secret · {name}")
        };
        let mut chip = div()
            .id(SharedString::from(format!("staged-secret:{}", secret.id)))
            .role(Role::Group)
            .aria_label(label.clone())
            .flex_none()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .pr(px(3.))
            .py(px(3.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(style::mix(p.surface, p.focus, 0.12)))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.text))
            .child(icon("shield", p.muted, 14.).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .child(style::clipped_text(name.clone().into(), label.into(), p)),
            );
        if secret.missing {
            let restore = self
                .action(
                    format!("restore-secret:{}", secret.id),
                    format!("Add {name} again"),
                    move |this, w, cx| this.open_secret_form(Some(name.clone()), w, cx),
                )
                .flex_none()
                .px(px(5.))
                .min_h(px(26.))
                .text_color(rgb(p.focus))
                .child("Add again");
            chip = chip.child(restore);
        } else {
            chip = chip.child(div().flex_none().text_color(rgb(p.muted)).child("Secret"));
        }
        chip.child(self.remove(
            format!("remove-secret:{}", secret.id),
            format!("Remove secret {}", secret.name),
            AgentIntent::RemoveStagedSecret(secret.id),
        ))
    }

    fn team_access(&mut self, choice: &SavedChoice, description: String) -> Div {
        let p = self.palette;
        let ink = crowbar_theme::ensure_contrast(p.focus, p.surface, 4.5);
        let review = self
            .action("review-team-access".into(), "Review access".into(), |this, w, cx| {
                this.dispatch_intent(
                    AgentIntent::Pick(crate::agent::slash::Run::ManageTeam(String::new())),
                    w,
                    cx,
                );
            })
            .aria_description("Team members have different access. Review or change the team with /team.")
            .w_full()
            .flex_none()
            .min_h(p.grow(24.))
            .gap(px(6.))
            .px(px(8.))
            .mt(px(4.))
            .bg(rgb(p.surface))
            .text_color(rgb(ink))
            .hover(Styled::underline)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Review access"))
            .child(
                div()
                    .ml_auto()
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
                    .text_color(rgb(p.muted))
                    .child("/team"),
            )
            .child(
                icon("chevron-right", ink, 14.)
                    .flex_none()
                    .debug_selector(|| "team-review-arrow".into()),
            );
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(p.interface.px(style::META))
            .line_height(p.interface.line(16.))
            .child(review)
            .children(choice.members.iter().enumerate().map(|(at, member)| {
                let mut access = member.access_label();
                if member.access.limited() {
                    access.push_str(" · No project edits");
                }
                let label = format!("{} · {} · {access}", member.role, member.target.model);
                let tip = description.clone();
                div()
                    .id(("team-access", at))
                    .role(Role::Label)
                    .aria_label(label)
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_color(rgb(p.text))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap_x(px(8.))
                            .justify_between()
                            .child(
                                div()
                                    .max_w_full()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(member.role.clone()),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .text_color(rgb(p.muted))
                                    .child(member.target.model.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(5.))
                            .when(member.access.limited(), |d| {
                                d.child(
                                    div()
                                        .debug_selector(move || format!("team-read-only:{at}"))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .h(p.interface.line(16.))
                                        .child(p.icon(crowbar_ui::Icon::Lock, p.muted, 14.)),
                                )
                            })
                            .child(div().flex_1().min_w_0().child(access)),
                    )
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
            }))
    }

    fn delegate(&mut self, delegate: &TurnDelegate) -> Stateful<Div> {
        let p = self.palette;
        let full = delegate.label();
        let access = delegate.access;
        let mut kind = "Delegate";
        let mut title = delegate.harness_label().to_owned();
        let mut effort = delegate.effort.clone();
        let mut model = delegate.model.clone();
        let mut tools = access.label().to_owned();
        let mut description = access.description().to_owned();
        let mut mixed = None;
        if let Some(choice) = &delegate.saved {
            description = choice.details();
            if let Some(team) = &choice.team {
                kind = "Team";
                title.clone_from(team);
                effort = match choice.members.len() {
                    1 => "1 role".into(),
                    n => format!("{n} roles"),
                };
                if let Some(first) = choice.members.first()
                    && choice
                        .members
                        .iter()
                        .all(|member| member.access == first.access && member.mode == first.mode)
                {
                    model = choice
                        .members
                        .iter()
                        .map(|member| member.role.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    tools = format!("{} · /team to change", first.access_label());
                } else {
                    mixed = Some(choice.as_ref());
                }
            } else if let Some(member) = choice.members.first() {
                kind = if member.continue_child.is_some() {
                    "Return"
                } else {
                    "Role"
                };
                title = format!("{} · {title}", member.role);
                tools = member.access_label();
                if choice.messages {
                    tools.push_str("\nMessages on");
                }
            }
        }
        div()
            .id("staged-delegate")
            .role(Role::Group)
            .aria_label(format!("Delegation target: {full}"))
            .aria_description(description.clone())
            .flex_none()
            .w_full()
            .min_w_0()
            .pl(px(8.))
            .pr(px(3.))
            .py(px(5.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(style::mix(p.surface, p.focus, 0.12)))
            .border_1()
            .border_color(rgb(style::mix(p.line, p.focus, 0.45)))
            .flex()
            .when_else(mixed.is_some(), Styled::items_start, Styled::items_center)
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(p.interface.px(style::META))
                            .line_height(p.interface.line(15.))
                            .text_color(rgb(p.muted))
                            .child(icon("robot", p.focus, 13.).flex_none())
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(p.focus))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(kind),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .child(style::clipped_text(title.into(), full.clone().into(), p)),
                            )
                            .child(
                                div()
                                    .id("delegate-effort")
                                    .role(Role::Label)
                                    .aria_label(effort.clone())
                                    .max_w(relative(0.28))
                                    .flex_none()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .child(effort),
                            ),
                    )
                    .map(|body| {
                        if let Some(choice) = mixed {
                            return body.child(self.team_access(choice, description));
                        }
                        body.child(
                            div()
                                .id("delegate-model")
                                .debug_selector(|| "staged-delegate-model".into())
                                .role(Role::Label)
                                .aria_label(model.clone())
                                .w_full()
                                .truncate()
                                .text_ellipsis_middle()
                                .text_size(p.interface.px(style::SMALL))
                                .line_height(p.interface.line(16.))
                                .text_color(rgb(p.text))
                                .child(style::clipped_text(model.into(), description.clone().into(), p)),
                        )
                        .child(
                            div()
                                .id("delegate-tools")
                                .role(Role::Label)
                                .aria_label(description.clone())
                                .w_full()
                                .text_size(p.interface.px(style::META))
                                .line_height(p.interface.line(16.))
                                .text_color(rgb(p.muted))
                                .child(tools)
                                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(description.clone(), p)).into()),
                        )
                    }),
            )
            .child(self.remove(
                "remove-staged-delegate".into(),
                if kind == "Delegate" {
                    "Remove delegate target".into()
                } else {
                    format!("Remove {full}")
                },
                AgentIntent::RemoveStagedDelegate,
            ))
    }

    fn file(
        &self,
        open: Stateful<Div>,
        glyph: &'static str,
        name: String,
        size: Option<String>,
        remove: Stateful<Div>,
    ) -> Div {
        let p = self.palette;
        div()
            .w_full()
            .flex_none()
            .min_w_0()
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.surface))
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(3.))
            .child(
                open.flex_1()
                    .min_w_0()
                    .h(p.grow(30.))
                    .px(px(7.))
                    .gap(px(6.))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(icon(glyph, p.muted, 14.).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .text_size(p.interface.px(style::SMALL))
                            .text_color(rgb(p.text))
                            .child(name),
                    )
                    .when_some(size, |d, sz| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(p.interface.px(style::META))
                                .text_color(rgb(p.muted))
                                .child(sz),
                        )
                    }),
            )
            .child(remove)
    }

    fn append_files(&mut self, rows: &mut Vec<AnyElement>, controller: &AgentRenderSnapshot) {
        let p = self.palette;
        let secrets = !controller.staged_secrets.is_empty();
        let total =
            controller.staged_images.len() + controller.staged_documents.len() + controller.staged_secrets.len();
        if total > 1 {
            rows.push(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(5.))
                    .text_size(p.interface.px(style::META))
                    .text_color(rgb(p.muted))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if secrets {
                        format!("{total} attachments")
                    } else {
                        format!("{total} files")
                    })
                    .child(
                        self.remove(
                            "clear-attachments".into(),
                            "Clear attachments".into(),
                            AgentIntent::ClearAttachments,
                        )
                        .child(if secrets { "Clear all" } else { "Clear files" }),
                    )
                    .into_any_element(),
            );
        }
        for secret in &controller.staged_secrets {
            rows.push(self.secret(secret).into_any_element());
        }
        let images = Rc::new(controller.staged_images.clone());
        for (index, img) in images.iter().enumerate() {
            let list = images.clone();
            let name = img
                .label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("image.png")
                .to_string();
            let title = format!("{} · {} × {}", name, img.width, img.height);
            let open = self
                .action(
                    format!("preview-image:{}", img.id),
                    format!("Preview {name}"),
                    move |this, w, cx| {
                        this.open_lightbox_staged_list(&list, index, w, cx);
                    },
                )
                .aria_description(title.clone())
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(title.clone(), p)).into());
            let remove = self.remove(
                format!("remove-image:{}", img.id),
                format!("Remove {name}"),
                AgentIntent::RemoveStagedImage(img.id),
            );
            rows.push(self.file(open, "image", name, None, remove).into_any_element());
        }
        for doc in &controller.staged_documents {
            let path = doc.path.clone();
            let size = doc.size.map(crate::composer_attachments::format_byte_size);
            let title = size.as_ref().map_or_else(|| path.clone(), |s| format!("{path} · {s}"));
            let open = self
                .action(
                    format!("open-document:{}", doc.id),
                    format!("Open {}", doc.name),
                    move |this, w, cx| {
                        this.dispatch_intent(AgentIntent::OpenDocument(path.clone()), w, cx);
                    },
                )
                .aria_description(title.clone())
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(title.clone(), p)).into());
            let remove = self.remove(
                format!("remove-document:{}", doc.id),
                format!("Remove {}", doc.name),
                AgentIntent::RemoveStagedDocument(doc.id),
            );
            rows.push(
                self.file(open, "file", doc.name.clone(), size, remove)
                    .into_any_element(),
            );
        }
    }
}

fn warning(id: &'static str, role: Role, message: &str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(role)
        .aria_label(message.to_owned())
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(4.))
        .min_h(p.grow(24.))
        .child(icon("alert", p.warning(), 13.).flex_none())
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(16.))
                .text_color(rgb(p.text))
                .child(message.to_owned()),
        )
}

impl AgentSurface {
    pub(super) fn staged_material(
        &self,
        controller: &AgentRenderSnapshot,
        width: f32,
        constrained: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let storage = controller.draft_save_failed.then(|| {
            warning(
                "draft-storage",
                Role::Alert,
                "Drafts could not be saved. Keep the shell open and check local storage.",
                p,
            )
        });
        if !has_material(controller) {
            return None;
        }
        let height = f32::from(window.viewport_size().height);
        let mut tray = Tray {
            surface: self,
            scroll: self.quote_tray_scroll(),
            palette: p,
            window,
            cx,
        };
        let previous = tray.window.use_state(tray.cx, |_, _| std::cell::Cell::new(None));
        let key = controller
            .state
            .thread()
            .or(controller.active_unsent.as_deref())
            .map(str::to_owned);
        let notice = controller.attachment_notice.clone();
        let save_failed = controller.draft_save_failed;
        let old = previous
            .read(tray.cx)
            .replace(Some((key.clone(), notice.clone(), save_failed)));
        if old.is_none_or(|(draft, prior, failed)| {
            draft != key || (save_failed && !failed) || (notice.is_some() && prior != notice)
        }) {
            tray.scroll.set_offset(Point::default());
        }
        let mut rows = Vec::new();
        rows.extend(storage.map(IntoElement::into_any_element));
        if let Some(notice) = &controller.attachment_notice {
            rows.push(
                warning("attachment-notice", Role::Status, notice, p)
                    .child(tray.remove(
                        "dismiss-attachment-notice".into(),
                        "Dismiss attachment notice".into(),
                        AgentIntent::DismissAttachmentNotice,
                    ))
                    .into_any_element(),
            );
        }
        if let Some(goal) = &controller.staged_goal {
            rows.push(tray.goal(goal).into_any_element());
        }
        if let Some(delegate) = &controller.staged_delegate {
            rows.push(tray.delegate(delegate).into_any_element());
        }
        let grown = |designed: f32| f32::from(p.grow(designed));
        let limit = if controller.staged_quotes.is_empty() {
            grown(188.)
        } else {
            tray_height(height, self.quote_editing_id().is_some(), p)
        };
        let tallest = if constrained {
            compact_limit(controller, height, p)
        } else {
            (height - grown(232.)).clamp(grown(TRAY_LEAST), limit)
        };
        let undo = grown(style::CONTROL) + 4.;
        let pinned = controller.removed_quotes > 0 && tallest >= undo + grown(TRAY_LEAST);
        let limit = if pinned { tallest - undo } else { tallest };
        tray.staged_quote_rows(&mut rows, controller, width, limit);
        tray.append_files(&mut rows, controller);
        let footer = match tray.quote_undo(controller.removed_quotes, pinned) {
            Some(bar) if pinned => Some(bar),
            Some(bar) => {
                rows.push(bar.into_any_element());
                None
            }
            None => None,
        };
        Some(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .pt(px(6.))
                .pl(px(TRAY_INSET))
                .gap(px(4.))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .child(tray_stack(limit, &tray.scroll).pr(px(TRAY_INSET + 4.)).children(rows))
                        .child(controls::overflow(tray.scroll, field_fill(p), p, false)),
                )
                .children(footer.map(|bar| bar.mr(px(TRAY_INSET)))),
        )
    }
}
