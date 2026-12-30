use super::*;
use crowbar_protocol::lever::SideContext;

const PAGE: usize = 3;

struct Choice {
    id: String,
    name: String,
    draft: bool,
    status: &'static str,
}

fn choices(controller: &AgentRenderSnapshot, parent: &str) -> Vec<Choice> {
    let drafts = controller
        .unsent_threads
        .iter()
        .filter(|d| {
            d.side.as_ref().is_some_and(|s| s.thread == parent) && controller.active_unsent.as_ref() != Some(&d.id)
        })
        .map(|draft| Choice {
            id: draft.id.clone(),
            name: draft.title(),
            draft: true,
            status: "Draft",
        });
    let state = &controller.state;
    let saved = state
        .threads()
        .iter()
        .filter(|t| {
            !t.archived
                && state.thread() != Some(t.thread.as_str())
                && t.side.as_ref().is_some_and(|s| !s.independent && s.thread == parent)
        })
        .map(|t| Choice {
            id: t.thread.clone(),
            name: rows::row_title_or_untitled(&t.title),
            draft: false,
            status: if t.waiting {
                "Waiting"
            } else if t.working {
                "Working"
            } else if controller.draft_threads.contains(&t.thread) {
                "Draft"
            } else if t.unread {
                "Unread"
            } else {
                ""
            },
        });
    drafts.chain(saved).collect()
}

fn choices_label(choices: &[Choice], open: bool, in_side: bool) -> String {
    let drafts = choices.iter().filter(|choice| choice.draft).count();
    let threads = choices.len() - drafts;
    if open {
        return match (threads, drafts) {
            (0, _) => "Hide Side drafts",
            (_, 0) => "Hide Side threads",
            _ => "Hide Side list",
        }
        .into();
    }
    let draft = if drafts == 1 { "draft" } else { "drafts" };
    if threads == 0 {
        return format!("{drafts} Side {draft}");
    }
    if drafts == 0 && in_side {
        return format!("Switch Side ({threads})");
    }
    let thread = if threads == 1 { "thread" } else { "threads" };
    if drafts == 0 {
        format!("{threads} Side {thread}")
    } else {
        format!("{threads} Side {thread} · {drafts} {draft}")
    }
}

fn shared_folder(cwd: Option<&str>, home: Option<&str>) -> String {
    match cwd.filter(|cwd| !cwd.is_empty()) {
        Some(cwd) => format!(
            "Works in {}, the same folder as its parent.",
            display_folder_path(cwd, home)
        ),
        None => "Works in the same folder as its parent.".into(),
    }
}

fn line(id: &'static str, text: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .w_full()
        .min_w_0()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(text)
}

impl AgentSurface {
    pub(super) fn side_details(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        beside: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let attached = state.side().is_none_or(|s| !s.independent);
        let parent = state.side_parent().or_else(|| state.thread())?;
        let choices = if attached {
            choices(controller, parent)
        } else {
            Vec::new()
        };
        if !state.in_side() && choices.is_empty() {
            return None;
        }
        let enabled = state.connected() && !state.is_busy() && !controller.project.saving;
        let origin = state.threads().iter().find(|t| t.thread == parent && !t.archived);
        let copy = state
            .open_thread_summary()
            .or(origin)
            .and_then(|row| row.copy.as_deref());
        let shared_copy = copy.is_some_and(|copy| !copy.copy_removed)
            && origin.is_some_and(|row| state.cwd() == Some(row.cwd.as_str()));
        let mut panel = div()
            .w(px(column))
            .mx_auto()
            .flex_none()
            .px(px(style::GUTTER))
            .pb(px(5.))
            .flex()
            .flex_col();
        let mut actions = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.));
        if controller.confirm_promotion {
            let thread = state.thread()?;
            let place = if shared_copy {
                " It stays in the same copy. Both threads see the same edits."
            } else if copy.is_some_and(|copy| !copy.copy_removed) {
                " It stays in the same copy."
            } else {
                ""
            };
            let message = format!(
                "Make this Side independent? It appears in Threads and keeps working when the parent stops.{place} It keeps its access if both modes allow it. Otherwise it only reads and asks first until you choose a mode. Other threads can find it where history access allows."
            );
            let cancel = self.evidence_action(ThreadAction::CancelPromotion, "Cancel".into(), true, p, cx);
            let confirm = self.evidence_action(
                ThreadAction::ConfirmPromotion(thread.into()),
                "Make independent".into(),
                enabled,
                p,
                cx,
            );
            return Some(
                panel
                    .child(line("side-promotion", message, p))
                    .child(actions.child(cancel).child(confirm)),
            );
        }
        if state.in_side() {
            if !beside && let Some(origin) = origin {
                let name = rows::row_title_or_untitled(&origin.title);
                panel = panel.child(line("side-parent", format!("Side · {name}"), p).text_ellipsis());
            }
            let context = match state.side() {
                None => "Starts with the parent’s access and text where available. Nothing returns automatically."
                    .to_owned(),
                Some(side) => match side.context {
                    SideContext::Checking => "Opening with the parent’s access and context.".into(),
                    SideContext::Native => format!("Native history through parent turn {}.", side.turn),
                    SideContext::Handoff => format!(
                        "Recent text through parent turn {}. Files, shares and tools omitted.",
                        side.turn
                    ),
                },
            };
            panel = panel.child(line("side-context", context, p));
            if shared_copy {
                panel = panel.child(line(
                    "side-folder",
                    "Shares the parent’s copy. Both threads see the same edits.",
                    p,
                ));
            } else if copy.is_some_and(|copy| !copy.copy_removed) {
                panel = panel.child(line("side-folder", "Works in the same managed copy it started in.", p));
            } else if attached && origin.is_some() && copy.is_none() {
                panel = panel.child(line(
                    "side-folder",
                    shared_folder(state.cwd(), controller.project.browse_home.as_deref()),
                    p,
                ));
            }
            if origin.is_none() {
                panel = panel.child(line("side-parent-missing", "The parent is unavailable.", p));
            } else if beside || !attached {
                actions = actions.child(self.evidence_action(
                    ThreadAction::BackFromSide,
                    if attached { "Close Side" } else { "Open parent" }.into(),
                    enabled,
                    p,
                    cx,
                ));
            }
            if let Some(thread) = state.thread().filter(|_| attached) {
                actions = actions.child(self.evidence_action(
                    ThreadAction::AskPromotion(thread.into()),
                    "Make independent".into(),
                    enabled,
                    p,
                    cx,
                ));
            } else if !attached {
                actions = actions.child(
                    div()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child("Independent"),
                );
            }
        }
        if choices.is_empty() {
            return Some(panel.child(actions));
        }
        let open = controller.side_choices.is_some();
        let count = choices.len();
        let label = choices_label(&choices, open, state.in_side());
        actions = actions.child(
            self.evidence_action(ThreadAction::SideChoices((!open).then_some(0)), label, enabled, p, cx)
                .aria_expanded(open)
                .child(disclosure_icon(open, p.muted)),
        );
        if let Some(first) = controller.side_choices {
            let start = first.min((count - 1) / PAGE * PAGE);
            if start > 0 {
                actions = actions.child(self.evidence_action(
                    ThreadAction::SideChoices(Some(start.saturating_sub(PAGE))),
                    "Previous".into(),
                    enabled,
                    p,
                    cx,
                ));
            }
            if start + PAGE < count {
                actions = actions.child(self.evidence_action(
                    ThreadAction::SideChoices(Some(start + PAGE)),
                    "Next".into(),
                    enabled,
                    p,
                    cx,
                ));
            }
            panel = panel.child(actions);
            for choice in choices.into_iter().skip(start).take(PAGE) {
                let id = format!("side-open:{}", choice.id);
                let click = if choice.draft {
                    ThreadAction::OpenDraft(choice.id.clone())
                } else {
                    ThreadAction::Open(choice.id.clone())
                };
                let enter = click.clone();
                let mut row = div()
                    .id(SharedString::from(id.clone()))
                    .relative()
                    .role(Role::Button)
                    .aria_label(format!("Open Side · {} {}", choice.name, choice.status))
                    .aria_disabled(!enabled)
                    .w_full()
                    .min_w_0()
                    .h(p.grow(28.))
                    .flex()
                    .items_center()
                    .px(px(4.))
                    .gap(px(8.))
                    .border_1()
                    .border_color(transparent_black())
                    .rounded(px(style::RADIUS_S))
                    .text_size(p.interface.px(style::SMALL))
                    .child(div().min_w_0().flex_1().text_ellipsis().child(choice.name))
                    .child(div().flex_none().text_color(rgb(p.muted)).child(choice.status))
                    .child(self.control(id, false));
                if enabled {
                    row = row
                        .tab_index(0)
                        .cursor_pointer()
                        .focus(style::button_focus(p))
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            this.action(enter.clone(), w, cx);
                        }));
                }
                panel = panel.child(row);
            }
            Some(panel)
        } else {
            Some(panel.child(actions))
        }
    }
}
