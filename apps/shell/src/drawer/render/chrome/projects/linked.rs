use super::super::super::controls::{button_colors, button_frame};
use super::super::super::notes::line;
use super::*;
use crate::agent::controller::{LinkedAction as Pick, LinkedDraft, LinkedPage, LinkedView, PeerThreads};
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::{FleetPair, LinkedProject, ProjectStart, ThreadState};
use std::fmt::Write as _;

pub(super) fn title(view: &LinkedView) -> String {
    match &view.page {
        LinkedPage::Machines => "Paired machines".into(),
        LinkedPage::Address { pair, .. } => format!("Find a project on {}", pair.peer.name),
        LinkedPage::Offer { .. } => "Link these folders?".into(),
        LinkedPage::Unlink(_) => "Unlink these folders?".into(),
        LinkedPage::SavedDraft { confirming: true, .. } => "Discard this draft?".into(),
        LinkedPage::SavedDraft { .. } => "Saved draft".into(),
        LinkedPage::Threads(peer) if peer.confirming_discard => "Discard this draft?".into(),
        LinkedPage::Threads(peer) => {
            let name = &peer.link.destination.pair.peer.name;
            match (peer.composing, &peer.record) {
                (true, _) if peer.target().is_some() => format!("Reply on {name}"),
                (true, _) => format!("New thread on {name}"),
                (false, Some(record)) => format!("{} · {name}", rows::row_title_or_untitled(&record.thread.title)),
                _ => format!("{} on {name}", peer.link.name),
            }
        }
    }
}

fn choices(start: &ProjectStart) -> String {
    let mut settings = vec![
        start.instance.as_deref().unwrap_or("No harness"),
        start.model.as_deref().unwrap_or("Default Model"),
    ];
    settings.extend(start.effort.as_deref());
    settings.push(start.mode.as_deref().unwrap_or("Check access on the owner"));
    let mut settings = settings.join(" · ");
    for (name, enabled) in &start.switches {
        let state = if *enabled { "on" } else { "off" };
        let _ = write!(settings, " · {name} {state}");
    }
    settings
}

pub(super) fn group() -> Div {
    div().w_full().flex_none().flex().flex_col().gap(px(6.))
}

pub(super) fn actions() -> Div {
    div().w_full().flex_none().flex().flex_wrap().gap(px(6.))
}

pub(super) fn heading(label: impl Into<SharedString>, p: Palette) -> Div {
    line(label, p.text, p)
        .text_size(p.interface.px(style::BODY))
        .line_height(p.interface.line(20.))
        .font_weight(FontWeight::SEMIBOLD)
}

pub(super) fn machine(pair: &FleetPair, p: Palette) -> Div {
    group()
        .child(heading(pair.peer.name.clone(), p))
        .child(line(pair.peer.id.0.clone(), p.muted, p).font(literal_font(p.mono)))
}

fn folder(link: &LinkedProject, p: Palette) -> Div {
    group()
        .child(heading(
            format!("{} on {}", link.name, link.destination.pair.peer.name),
            p,
        ))
        .child(line(link.place.folder.clone(), p.text, p))
        .child(line(
            format!("{} · {}", link.place.project, link.destination.address),
            p.muted,
            p,
        ))
}

struct Panel<'a, 'b> {
    surface: &'a AgentSurface,
    project: &'a ProjectFormState,
    view: &'a LinkedView,
    p: Palette,
    window: &'a mut Window,
    cx: &'a mut Context<'b, AgentSurface>,
}

impl Panel<'_, '_> {
    fn button(&mut self, id: &str, text: impl Into<SharedString>, pick: Pick) -> Stateful<Div> {
        let primary = matches!(pick, Pick::Send | Pick::Link | Pick::Inspect | Pick::Resolve);
        let enabled = !self.view.busy() && (pick != Pick::Send || !self.surface.linked_send_blocked(self.cx));
        let label = text.into();
        let p = self.p;
        let id = format!("linked-{id}");
        let button = button_frame(
            SharedString::from(id.clone()).into(),
            label.clone(),
            enabled,
            button_colors(p, primary),
            primary,
            p,
        )
        .flex_none()
        .max_w_full()
        .child(label)
        .child(self.surface.visible_control(id));
        if !enabled {
            return button;
        }
        let button = reveal_on_focus(button, &[self.surface.project_review_scroll()], self.window, self.cx);
        activate_button(
            button.hover(move |s| {
                if primary {
                    s.opacity(0.9)
                } else {
                    s.bg(rgb(style::popover_row_focus(p)))
                }
            }),
            move |surface, w, cx| {
                surface.dispatch_intent(AgentIntent::Linked(pick.clone()), w, cx);
            },
            self.cx,
        )
    }

    fn field(&self, id: &'static str) -> Div {
        project_field(
            &self.surface.frame,
            self.surface.project_search.clone(),
            id,
            None,
            self.p,
            self.window,
            self.cx,
        )
        .flex_none()
    }

    fn local(&self) -> Div {
        let Some(project) = self.project.get(&self.view.local) else {
            return line("The local project is unavailable.", self.p.danger(), self.p);
        };
        group()
            .child(heading(format!("{} on this machine", project.name), self.p))
            .child(line(
                display_folder_path(&project.primary, self.project.browse_home.as_deref()),
                self.p.muted,
                self.p,
            ))
    }

    fn machines(&mut self) -> Div {
        let p = self.p;
        let project = self.view.local.clone();
        let here = self
            .surface
            .button(
                "linked-new-here",
                "New thread here",
                ThreadAction::NewInProject(project),
                !self.view.busy(),
                p,
                self.cx,
            )
            .child(self.surface.visible_control("linked-local".into()));
        let mut body = group().gap(px(12.)).child(self.local()).child(actions().child(here));
        for link in &self.view.links {
            let pair = &link.destination.pair;
            let owner = &pair.peer.id.0;
            let paired = self.view.pairs.contains(pair);
            let mut controls = actions();
            if paired {
                controls = controls
                    .child(self.button(
                        &format!("visit:{owner}"),
                        format!("Open on {}", pair.peer.name),
                        Pick::Visit(pair.pairing.clone()),
                    ))
                    .child(self.button(
                        &format!("address:{owner}"),
                        "Check address",
                        Pick::Address(pair.pairing.clone()),
                    ));
            }
            controls = controls.child(self.button(
                &format!("unlink:{owner}"),
                "Unlink…",
                Pick::ReviewUnlink(pair.pairing.clone()),
            ));
            let drafts = self.project.linked.drafts.iter().filter(|d| d.belongs_to(link)).count();
            body = body.child(
                group()
                    .child(folder(link, p))
                    .child(line(owner.clone(), p.muted, p).font(literal_font(p.mono)))
                    .when(!paired, |g| {
                        g.child(line(
                            "This pairing is unavailable. Check it on both machines.",
                            p.danger(),
                            p,
                        ))
                    })
                    .when(paired && drafts > 0, |g| {
                        g.child(line(format!("Drafts here for this machine · {drafts}"), p.muted, p))
                    })
                    .child(controls),
            );
        }
        for pair in &self.view.pairs {
            if self.view.links.iter().any(|l| &l.destination.pair == pair) {
                continue;
            }
            let id = &pair.peer.id.0;
            body = body.child(group().child(machine(pair, p)).child(actions().child(self.button(
                &format!("address:{id}"),
                format!("Link a folder on {}…", pair.peer.name),
                Pick::Address(pair.pairing.clone()),
            ))));
        }
        for (index, draft) in self.project.linked.drafts.iter().enumerate() {
            if !self.view.recoverable(draft) {
                continue;
            }
            let label = draft.thread.as_ref().map_or_else(
                || "Review saved draft".to_owned(),
                |id| format!("Review saved reply to {id}"),
            );
            body = body.child(
                group()
                    .child(heading(draft.place.folder.clone(), p))
                    .child(line(format!("Original owner · {}", draft.place.owner.0), p.muted, p))
                    .child(actions().child(self.button(&format!("recover:{index}"), label, Pick::RecoverDraft(index)))),
            );
        }
        if self.view.pairs.is_empty() && !self.view.busy() {
            body = body.child(line(
                "To link a folder, pair the machines in the terminal with crowbar-agent fleet.",
                p.muted,
                p,
            ));
        }
        body.child(actions().child(self.button("machines", "Refresh", Pick::Machines)))
    }

    fn recover_controls(&mut self, draft: &LinkedDraft) -> Div {
        let mut controls = actions();
        if !draft.text.is_empty() {
            controls = controls.child(self.button("copy-draft", "Copy text", Pick::CopyDraft));
        }
        controls.child(self.button("discard-draft", "Discard…", Pick::ReviewDiscard))
    }

    fn confirm_discard(&mut self) -> Div {
        let p = self.p;
        group()
            .child(line(
                "Discarding removes the saved draft here. Work on the owner continues.",
                p.text,
                p,
            ))
            .child(
                actions()
                    .child(self.button("confirm-discard", "Discard draft", Pick::DiscardDraft))
                    .child(self.button("keep-draft", "Keep draft", Pick::Back)),
            )
    }

    fn saved_draft(&mut self, draft: &LinkedDraft, confirming: bool) -> Div {
        let p = self.p;
        let mut body = group()
            .child(heading(draft.place.folder.clone(), p))
            .child(line(format!("Original owner · {}", draft.place.owner.0), p.muted, p))
            .child(line(format!("Project · {}", draft.place.project), p.muted, p));
        if let Some(thread) = &draft.thread {
            body = body.child(line(format!("Reply to {thread}"), p.text, p));
        }
        if let Some(sent) = &draft.submitted {
            body = body
                .child(line(format!("Message key · {}", sent.key), p.muted, p))
                .child(line(
                    "The owner may have accepted this message. Check the original machine before sending again.",
                    p.text,
                    p,
                ));
        }
        if confirming {
            return body.child(self.confirm_discard());
        }
        body = body.child(line(
            "This draft stays here. Sending requires the original pairing and folder.",
            p.text,
            p,
        ));
        body.child(self.recover_controls(draft))
            .child(line(draft.text.clone(), p.text, p))
    }

    fn page(&mut self) -> Div {
        let p = self.p;
        match &self.view.page {
            LinkedPage::Machines => self.machines(),
            LinkedPage::SavedDraft { draft, confirming } => self.saved_draft(draft, *confirming),
            LinkedPage::Address { pair, .. } => group()
                .child(machine(pair, p))
                .child(line("On that machine, share one project with crowbar-agent fleet share-project. Enter the address it shows.", p.muted, p))
                .child(self.field("linked-address"))
                .child(actions().child(self.button("inspect", "Check folder", Pick::Inspect))),
            LinkedPage::Offer { destination, offer, suggested } => {
                let mut body = group().child(self.local())
                    .child(machine(&destination.pair, p))
                    .child(heading(offer.name.clone(), p))
                    .child(line(offer.place.folder.clone(), p.text, p))
                    .child(line(format!("{} · {}", offer.place.project, destination.address), p.muted, p))
                    .child(line(choices(&offer.start), p.muted, p));
                if *suggested {
                    body = body.child(line("These folders have the same Git remote. Check both paths before linking.", p.text, p));
                }
                body.child(line("Only the link is saved here. Files, history, access and command trust stay on each machine.", p.muted, p))
                    .child(actions().child(self.button("link", "Link folders", Pick::Link)))
            }
            LinkedPage::Unlink(link) => group()
                .child(self.local())
                .child(folder(link, p))
                .child(line("This removes the link here. Both folders, existing drafts and threads stay in place. Work on the owner continues.", p.muted, p))
                .child(actions().child(self.button("confirm-unlink", "Unlink folders", Pick::Unlink))),
            LinkedPage::Threads(peer) => {
                let pane = if peer.composing { self.compose(peer) } else if peer.record.is_some() {
                    self.record(peer)
                } else { self.threads(peer) };
                group().gap(px(12.)).child(folder(&peer.link, p)).child(pane)
            }
        }
    }

    fn threads(&mut self, peer: &PeerThreads) -> Div {
        let p = self.p;
        let owner = &peer.link.destination.pair.peer.name;
        let mut controls = actions().child(self.button("search", "Search", Pick::Search));
        let draft = peer.draft(&self.project.linked.drafts);
        if draft.is_some() || peer.start.is_some() {
            let label = if draft.is_some() {
                "Continue draft"
            } else {
                "New thread"
            };
            controls = controls.child(self.button("new", format!("{label} on {owner}"), Pick::Compose));
        }
        let mut body = group().child(self.field("linked-query")).child(controls);
        if let Some(target) = &peer.accepted {
            body = body.child(self.button(
                "accepted",
                format!("Open {} on {owner}", target.thread),
                Pick::Open(target.thread.clone()),
            ));
        }
        for draft in &self.project.linked.drafts {
            if draft.belongs_to(&peer.link)
                && let Some(id) = &draft.thread
            {
                body = body.child(self.button(
                    &format!("draft:{id}"),
                    format!("Return to draft · {id} on {owner}"),
                    Pick::Open(id.clone()),
                ));
            }
        }
        if peer.searched.as_ref() != Some(&peer.query) {
            return body;
        }
        if peer.rows.is_empty() && !self.view.busy() && self.view.error.is_none() {
            let text = if peer.query.is_empty() {
                "No shared threads in this folder."
            } else {
                "No matching threads on this machine."
            };
            body = body.child(line(text, p.muted, p));
        }
        for thread in &peer.rows {
            let id = &thread.target.thread;
            let title = rows::row_title_or_untitled(&thread.title);
            let hint = if thread.waiting {
                "Needs attention"
            } else {
                thread.state.as_str()
            };
            body = body
                .child(self.button(
                    &format!("open:{id}"),
                    format!("{title} · {owner}"),
                    Pick::Open(id.clone()),
                ))
                .child(line(format!("{id} · {hint}"), p.muted, p));
        }
        if peer.next.is_some() {
            body = body.child(actions().child(self.button("more", "More threads", Pick::More)));
        }
        body
    }

    fn record(&mut self, peer: &PeerThreads) -> Div {
        let Some(record) = &peer.record else { return group() };
        let p = self.p;
        let thread = &record.thread;
        let owner = &peer.link.destination.pair.peer.name;
        let mut controls = actions().child(self.button("refresh", "Refresh", Pick::Refresh));
        if thread.state == ThreadState::Working && thread.turn.is_some() {
            controls = controls.child(self.button("stop", format!("Stop on {owner}"), Pick::Stop));
        }
        if peer.start().is_some() || peer.draft(&self.project.linked.drafts).is_some() {
            controls = controls.child(self.button("reply", format!("Reply on {owner}"), Pick::Compose));
        }
        let mut body = group()
            .child(heading(rows::row_title_or_untitled(&thread.title), p))
            .child(line(
                format!("{} · {}", thread.target.thread, thread.state.as_str()),
                p.muted,
                p,
            ))
            .child(line(choices(&thread.start), p.muted, p))
            .child(controls);
        if thread.waiting {
            body = body.child(line(format!("Answer the open request on {owner}."), p.text, p));
        }
        if record.before.is_some() {
            body = body.child(actions().child(self.button("earlier", "Earlier turns", Pick::Earlier)));
        }
        if thread.state == ThreadState::Working || record.turns.is_empty() {
            let status = if thread.state == ThreadState::Working {
                "Shared messages appear when work ends."
            } else {
                "No messages are available to share. Check this thread on its machine."
            };
            body = body.child(
                line(status, p.muted, p)
                    .id("linked-messages")
                    .role(Role::Status)
                    .aria_label(status),
            );
        }
        for turn in &record.turns {
            let mut row = group()
                .mt(px(6.))
                .child(heading(format!("You · {}", turn.turn), p))
                .child(
                    line(turn.message.clone(), p.text, p)
                        .text_size(p.interface.px(style::BODY))
                        .line_height(p.interface.line(21.)),
                )
                .child(heading(format!("Agent on {owner} · {}", turn.state.as_str()), p))
                .child(
                    line(turn.answer.clone(), p.text, p)
                        .text_size(p.interface.px(style::BODY))
                        .line_height(p.interface.line(21.)),
                );
            if turn.partial {
                row = row.child(line("Open this turn on its machine for the full message.", p.muted, p));
            }
            body = body.child(row);
        }
        body
    }

    fn compose(&mut self, peer: &PeerThreads) -> Div {
        let p = self.p;
        let draft = peer.draft(&self.project.linked.drafts);
        let mut body = group();
        if let Some(record) = &peer.record {
            let label = format!(
                "Reply to {} · {}",
                rows::row_title_or_untitled(&record.thread.title),
                record.thread.target.thread
            );
            body = body.child(
                heading(label.clone(), p)
                    .id("linked-reply-heading")
                    .role(Role::Heading)
                    .aria_label(label),
            );
        } else if let Some(target) = peer.target() {
            body = body.child(heading(format!("Draft reply to {}", target.thread), p));
        }
        if let Some(draft) = draft
            && let Some(sent) = &draft.submitted
        {
            body = body.child(line(choices(&sent.expected), p.muted, p)).child(line(
                format!("Message key · {}", sent.key),
                p.muted,
                p,
            ));
            if peer.confirming_discard {
                body = body.child(self.confirm_discard());
            } else if !self.view.busy() {
                if peer.can_revise() {
                    body = body
                        .child(
                            actions()
                                .when(peer.can_retry(), |g| {
                                    g.child(self.button("retry", "Retry message", Pick::Send))
                                })
                                .child(self.button("revise", "Edit as new", Pick::Revise)),
                        )
                        .child(self.recover_controls(draft));
                } else {
                    body = body.child(actions().child(self.button("resolve", "Check receipt", Pick::Resolve)));
                }
            }
            return body.child(line(draft.text.clone(), p.text, p));
        }
        if let Some(start) = peer.start() {
            body = body.child(line(choices(start), p.muted, p));
        }
        let field = self.surface.linked_input();
        let focused = field.focus_handle(self.cx).is_focused(self.window);
        body = body.child(
            div()
                .relative()
                .w_full()
                .min_h(p.grow(76.))
                .px(px(8.))
                .py(px(6.))
                .flex()
                .rounded(px(style::RADIUS_M))
                .bg(rgb(field_fill(p)))
                .border_1()
                .border_color(rgb(if focused { p.focus } else { p.line }))
                .child(field.clone())
                .child(self.surface.visible_control("linked-message".into())),
        );
        if let Some(status) = field.read(self.cx).comment_paste_status() {
            body = body.child(
                line(status, p.muted, p)
                    .id("linked-paste")
                    .role(Role::Status)
                    .aria_label(status),
            );
        }
        let mut controls = actions();
        if peer.target().is_none() {
            let label = if draft.is_some_and(|d| d.require_images) {
                "Images required"
            } else {
                "Require images"
            };
            controls = controls.child(self.button("images", label, Pick::Images));
        }
        let owner = &peer.link.destination.pair.peer.name;
        if peer.start().is_some() {
            controls = controls.child(self.button("send", format!("Send to {owner}"), Pick::Send));
        } else {
            body = body.child(line(
                "Check the owner before sending. This draft stays here.",
                p.muted,
                p,
            ));
        }
        body.child(controls)
    }
}

pub(super) fn body(
    surface: &AgentSurface,
    project: &ProjectFormState,
    view: &LinkedView,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let mut panel = Panel {
        surface,
        project,
        view,
        p,
        window,
        cx,
    };
    let mut rows = group()
        .id("linked-project")
        .role(Role::Group)
        .aria_label(title(view))
        .min_h_0()
        .flex_shrink(1.)
        .overflow_y_scroll()
        .track_scroll(surface.project_review_scroll())
        .px(px(14.))
        .pb(px(14.))
        .gap(px(12.));
    if let Some(message) = &view.error {
        rows = rows.child(
            group()
                .id("linked-error")
                .role(Role::Alert)
                .aria_label(message.clone())
                .relative()
                .child(failure_card(message.clone(), p))
                .child(surface.visible_control("linked-error".into())),
        );
    }
    if let Some(message) = &view.notice {
        rows = rows.child(
            line(message.clone(), p.text, p)
                .id("linked-notice")
                .role(Role::Status)
                .aria_label(message.clone()),
        );
    }
    if view.busy() {
        rows = rows.child(
            line("Checking with Lever…", p.muted, p)
                .id("linked-busy")
                .relative()
                .child(surface.control("linked-busy".into(), false))
                .role(Role::Status),
        );
    }
    rows.child(panel.page())
}
