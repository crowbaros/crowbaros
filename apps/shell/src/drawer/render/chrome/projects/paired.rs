use super::super::super::controls::{button_colors, button_frame};
use super::super::super::notes::line;
use super::linked::{actions, group, heading, machine};
use super::*;
use crate::agent::controller::{OwnerList, PairedAction as Pick, PairedPage, PairedView};
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::{
    FleetDestination, PairedThread, PairedThreadRead, ReviewThreadMove, ThreadListing, ThreadState,
};

pub(super) fn title(view: &PairedView) -> &'static str {
    match view.page {
        PairedPage::Index => "Paired threads",
        PairedPage::Address { .. } => "Connect to a machine",
        PairedPage::Remote { .. } => "Read on the owner",
        PairedPage::Choose(_) => "Choose a destination",
        PairedPage::Review { retry: true, .. } => "Finish this move?",
        PairedPage::Review { .. } => "Move this thread?",
        PairedPage::Moved { .. } => "Thread moved",
    }
}

struct Panel<'a, 'b> {
    surface: &'a AgentSurface,
    view: &'a PairedView,
    p: Palette,
    window: &'a mut Window,
    cx: &'a mut Context<'b, AgentSurface>,
}

fn status(row: &PairedThread) -> &str {
    if row.archived {
        "Archived"
    } else if row.waiting {
        "Waiting for you"
    } else {
        match row.state {
            ThreadState::Idle => "Idle",
            ThreadState::Working => "Working",
            ThreadState::Done => "Done",
            ThreadState::Failed => "Failed",
            ThreadState::Stopped => "Stopped",
            ThreadState::Interrupted => "Interrupted",
            ThreadState::Other(_) => "Unknown",
        }
    }
}

fn details(row: &PairedThread, p: Palette) -> Div {
    let project = row.project.as_deref().unwrap_or("No project");
    group()
        .child(heading(rows::row_title_or_untitled(&row.title), p))
        .child(line(
            format!("{project} · {} · {}", row.thread, status(row)),
            p.muted,
            p,
        ))
}

impl Panel<'_, '_> {
    fn button(&mut self, id: &str, label: &'static str, action: Pick) -> Stateful<Div> {
        let primary = matches!(action, Pick::Connect | Pick::Confirm(_));
        let enabled = !self.view.busy();
        let p = self.p;
        let id = format!("paired-{id}");
        let button = button_frame(
            SharedString::from(id.clone()).into(),
            label.into(),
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
                surface.dispatch_intent(AgentIntent::Paired(action.clone()), w, cx);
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

    fn row(&mut self, list: &ThreadListing, row: &PairedThread) -> Stateful<Div> {
        let p = self.p;
        let id = &row.thread;
        let (machine_id, place) = match &list.owner {
            Some(owner) => {
                let machine = &owner.pair.peer;
                let state = if list.online {
                    "Read only"
                } else {
                    "Offline · last known"
                };
                (
                    machine.id.0.as_str(),
                    format!("{} · {state}", self.view.owner_label(machine)),
                )
            }
            None => ("here", "This machine".to_owned()),
        };
        let title = rows::row_title_or_untitled(&row.title);
        let project = row.project.as_deref().unwrap_or("No project");
        let mut body = details(row, p)
            .id(SharedString::from(format!("paired-row:{machine_id}:{id}")))
            .role(Role::Group)
            .aria_label(format!("{title} · {place} · {project} · {id} · {}", status(row)));
        let mut buttons = actions();
        if let Some(owner) = &list.owner {
            body = body.child(line(place, p.muted, p));
            if list.online {
                let read = Pick::Read {
                    pairing: owner.pair.pairing.clone(),
                    thread: id.clone(),
                };
                buttons = buttons.child(self.button(&format!("read:{machine_id}:{id}"), "Read", read));
            } else {
                return body;
            }
        } else {
            let read = if row.archived { "Read archive" } else { "Open here" };
            buttons = buttons.child(self.button(&format!("local:{id}"), read, Pick::Local(id.clone())));
            if let Some(entry) = list.departure(id) {
                let owner = self.view.owner_label(&entry.review.destination.pair.peer);
                if let Some(target) = &entry.received {
                    body = body.child(line(format!("Moved to {owner} · {target}"), p.text, p));
                } else if entry.abandoned || self.view.owner(Some(&entry.review.transfer.pairing)).is_none() {
                    body = body.child(line(
                        format!("Pairing removed. {owner} may already have this thread. This archive is read only."),
                        p.text,
                        p,
                    ));
                    if entry.abandoned {
                        buttons = buttons.child(self.button(
                            &format!("delete:{id}"),
                            "Delete archive…",
                            Pick::DeleteArchive(id.clone()),
                        ));
                    }
                } else {
                    body = body.child(line(
                        format!("Move to {owner} not confirmed. This archive is read only."),
                        p.text,
                        p,
                    ));
                    buttons =
                        buttons.child(self.button(&format!("retry:{id}"), "Check move", Pick::Choose(id.clone())));
                }
            } else if !row.archived {
                buttons = buttons.child(self.button(&format!("move:{id}"), "Move…", Pick::Choose(id.clone())));
            }
        }
        body.child(buttons)
    }

    fn section(&mut self, section: &OwnerList) -> Div {
        let p = self.p;
        let mut body = group().gap(px(10.)).pt(px(10.)).border_t_1().border_color(rgb(p.line));
        let query = self.view.query.trim().to_lowercase();
        let filter = |text: &str| text.to_lowercase().contains(&query);
        let (owner, all) = if let Some(peer) = &section.owner {
            let pair = &peer.pair;
            let machine_id = &pair.peer.id.0;
            let status = match &section.list {
                Some(list) if list.online => "Online · read only",
                Some(_) if peer.address.is_none() => "Offline · no address",
                Some(_) => "Offline · last known threads",
                None if section.error.is_some() => "Unavailable",
                None => "Checking…",
            };
            let label = if peer.address.is_some() {
                "Change address"
            } else {
                "Connect…"
            };
            body = body
                .child(machine(pair, p))
                .child(
                    line(status, p.text, p)
                        .id(SharedString::from(format!("paired-status:{machine_id}")))
                        .role(Role::Status)
                        .aria_label(status)
                        .relative()
                        .when_some(section.list.as_ref(), |line, list| {
                            let state = if list.online { "online" } else { "offline" };
                            line.child(self.surface.visible_control(format!("paired-{state}:{machine_id}")))
                        }),
                )
                .child(actions().child(self.button(
                    &format!("address:{machine_id}"),
                    label,
                    Pick::Address(pair.pairing.clone()),
                )));
            (machine_id.as_str(), filter(&pair.peer.name) || filter(machine_id))
        } else {
            let name = self.view.local.as_ref().map_or("This machine".to_owned(), |here| {
                format!("This machine · {}", self.view.owner_label(here))
            });
            let all = filter(&name) || self.view.local.as_ref().is_some_and(|local| filter(&local.id.0));
            body = body.child(heading(name, p));
            ("here", all)
        };
        if let Some(error) = &section.error {
            return body.child(failure_card(error.clone(), p));
        }
        let Some(list) = &section.list else { return body };
        let mut rows = list
            .threads
            .iter()
            .filter(|row| {
                all || filter(&row.title)
                    || filter(&row.thread)
                    || filter(row.project.as_deref().unwrap_or("No project"))
            })
            .peekable();
        if rows.peek().is_none() {
            let message = if !list.threads.is_empty() {
                "No matching threads"
            } else if list.online {
                "No threads"
            } else {
                "No saved threads"
            };
            return body.child(line(message, p.muted, p));
        }
        for row in rows.by_ref().take(section.visible) {
            body = body.child(self.row(list, row));
        }
        if rows.next().is_some() {
            body = body.child(actions().child(self.button(
                &format!("more:{owner}"),
                "Show more",
                Pick::More(section.pairing().map(str::to_owned)),
            )));
        }
        body
    }

    fn index(&mut self) -> Div {
        let p = self.p;
        let mut body = group()
            .gap(px(12.))
            .child(self.field("paired-search"))
            .child(actions().child(self.button("refresh", "Refresh", Pick::Refresh)));
        if self.view.owners.len() == 1 {
            body = body.child(line(
                "No paired machines. Use crowbar-agent fleet offer or pair in a terminal.",
                p.muted,
                p,
            ));
        }
        for section in &self.view.owners {
            body = body.child(self.section(section));
        }
        body
    }

    fn address(&mut self, pairing: &str) -> Div {
        let p = self.p;
        let Some(owner) = self.view.owner(Some(pairing)).and_then(|row| row.owner.as_ref()) else {
            return group();
        };
        group()
            .child(machine(&owner.pair, p))
            .child(line(
                "Run crowbar-agent fleet share-threads on that machine. Enter the address it prints. Lever checks the machine ID before saving it.",
                p.text,
                p,
            ))
            .child(self.field("paired-input"))
            .child(actions().child(self.button("connect", "Connect", Pick::Connect)))
    }

    fn remote(&mut self, destination: &FleetDestination, record: &PairedThreadRead) -> Div {
        let p = self.p;
        let mut body = group()
            .gap(px(12.))
            .child(machine(&destination.pair, p))
            .child(details(&record.row, p))
            .child(line("Read only. Continue or answer requests on the owner.", p.muted, p));
        let mut buttons = actions().child(self.button("latest", "Latest", Pick::Latest));
        if record.before.is_some() {
            buttons = buttons.child(self.button("earlier", "Earlier", Pick::Earlier));
        }
        body = body.child(buttons);
        if record.withheld {
            body = body.child(line(
                "Unfinished, private or large messages stay on the owner.",
                p.muted,
                p,
            ));
        }
        if record.turns.is_empty() && !record.withheld {
            body = body.child(line("No messages", p.muted, p));
        }
        for turn in &record.turns {
            body = body
                .child(heading("You", p))
                .child(line(turn.message.clone(), p.text, p))
                .child(heading("Agent", p))
                .child(line(turn.answer.clone(), p.text, p));
            if turn.partial {
                body = body.child(line("Open on the owner for the full text.", p.muted, p));
            }
        }
        body
    }

    fn choose(&mut self, id: &str) -> Div {
        let p = self.p;
        let Some(list) = self.view.here() else { return group() };
        let Some(row) = list.threads.iter().find(|row| row.thread == id) else {
            return group();
        };
        let previous = list.departure(id);
        let mut body = group().gap(px(12.)).child(details(row, p));
        if let Some(entry) = previous {
            body = body
                .child(line("Only the original pairing can finish this move.", p.text, p))
                .child(machine(&entry.review.destination.pair, p));
        }
        let mut available = false;
        for section in &self.view.owners {
            let Some(peer) = &section.owner else { continue };
            if previous.is_some_and(|entry| entry.review.destination.pair != peer.pair) {
                continue;
            }
            let pair = &peer.pair;
            if previous.is_none() {
                body = body.child(machine(pair, p));
            }
            if section.list.as_ref().is_some_and(|l| l.online) {
                available = true;
                body = body.child(actions().child(self.button(
                    &format!("review:{}", pair.peer.id.0),
                    "Review move",
                    Pick::Review(pair.pairing.clone()),
                )));
            } else {
                let status = if section.list.is_none() && section.error.is_none() {
                    "Checking…"
                } else {
                    "Offline"
                };
                body = body.child(line(status, p.muted, p));
            }
        }
        if !available {
            body = body.child(line(
                "Run crowbar-agent fleet share-threads with --accept-moves on a paired machine. Connect to its address in Paired threads.",
                p.text,
                p,
            ));
        }
        body.child(actions().child(self.button("cancel", "Back", Pick::Back)))
    }

    fn review(&mut self, serial: u64, review: &ReviewThreadMove, retry: bool) -> Div {
        let p = self.p;
        let pair = &review.destination.pair;
        let project = review.project.as_deref().unwrap_or("No project");
        let from = format!("From {} · {project}", pair.local.name);
        let label = if retry { "Finish move" } else { "Move thread" };
        let mut body = group()
            .gap(px(10.))
            .child(heading(rows::row_title_or_untitled(&review.title), p))
            .child(line(review.transfer.thread.clone(), p.muted, p))
            .child(heading(from, p))
            .child(line(pair.local.id.0.clone(), p.muted, p).font(literal_font(p.mono)))
            .child(heading("To", p))
            .child(machine(pair, p));
        if retry {
            body = body.child(line(
                "Check the receipt and finish delivery if needed. The archive stays read only.",
                p.text,
                p,
            ));
        }
        body.child(line(review.counts(), p.text, p))
            .child(line(
                "Keep a read-only archive here. Files, requests and permissions stay here.",
                p.text,
                p,
            ))
            .child(line(
                format!(
                    "Continue under No project with {} or the local default if unavailable. Choose access on the destination.",
                    review.transfer.instance
                ),
                p.text,
                p,
            ))
            .child(
                line(ReviewThreadMove::UNDO_WARNING, p.text, p)
                    .id("paired-undo-warning")
                    .role(Role::Label)
                    .aria_label(ReviewThreadMove::UNDO_WARNING),
            )
            .child(
                actions()
                    .child(self.button("cancel", "Cancel", Pick::Back))
                    .child(self.button("confirm", label, Pick::Confirm(serial))),
            )
    }

    fn page(&mut self) -> Div {
        match &self.view.page {
            PairedPage::Index => self.index(),
            PairedPage::Address { pairing, .. } => self.address(pairing),
            PairedPage::Remote { destination, record } => self.remote(destination, record),
            PairedPage::Choose(id) => self.choose(id),
            PairedPage::Review { serial, review, retry } => self.review(*serial, review, *retry),
            PairedPage::Moved { destination, thread } => group()
                .child(machine(&destination.pair, self.p))
                .child(line(format!("{thread} · No project"), self.p.text, self.p))
                .child(line(
                    "Choose access on the destination before continuing.",
                    self.p.text,
                    self.p,
                ))
                .child(actions().child(self.button("done", "Paired threads", Pick::Back))),
        }
    }
}

pub(super) fn body(
    surface: &AgentSurface,
    view: &PairedView,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let mut panel = Panel {
        surface,
        view,
        p,
        window,
        cx,
    };
    let mut rows = group()
        .id("paired-list")
        .role(Role::Group)
        .aria_label(title(view))
        .min_h_0()
        .flex_shrink(1.)
        .overflow_y_scroll()
        .track_scroll(surface.project_review_scroll())
        .px(px(14.))
        .pb(px(14.))
        .gap(px(12.));
    if let Some(error) = &view.error {
        rows = rows.child(
            group()
                .id("paired-error")
                .role(Role::Alert)
                .aria_label(error.clone())
                .relative()
                .child(failure_card(error.clone(), p))
                .child(surface.visible_control("paired-error".into())),
        );
    }
    if view.busy() {
        let status = if view.moving() {
            "Waiting for the destination to confirm the move…"
        } else {
            "Checking with Lever…"
        };
        rows = rows.child(line(status, p.muted, p).id("paired-busy").role(Role::Status));
    }
    rows.child(panel.page())
}
