// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::controller::child::{changed, metadata_change, own_copy, recheck_target, revision_changed};
use chrono::TimeZone;
use crowbar_actions::time_format::{self, TimeFormat};
use crowbar_protocol::lever::{
    DelegateEvidence, EvidenceSource, RESULT_EXCERPT_BYTES, TaskState, access_label, full_mode_name, is_known_mode,
};

fn when(at: i64, format: TimeFormat) -> String {
    chrono::Local.timestamp_opt(at, 0).single().map_or_else(
        || "Time unknown".into(),
        |at| format!("{}, {}", at.format("%b %-d"), time_format::clock(format, &at)),
    )
}

pub(super) fn link_ink(p: Palette) -> u32 {
    crowbar_theme::ensure_contrast(p.accent, style::block_fill(p), 4.5)
}

fn warning_fill(p: Palette) -> u32 {
    if p.is_dark() {
        style::mix(style::block_fill(p), p.warning(), 0.06)
    } else {
        style::mix(p.elevated(), p.warning(), 0.08)
    }
}

pub(super) fn stale_note(p: Palette) -> Div {
    let fill = style::mix(style::block_fill(p), p.warning(), if p.is_dark() { 0.08 } else { 0.12 });
    div()
        .flex_none()
        .rounded(px(style::RADIUS_S))
        .px(px(6.))
        .bg(rgb(fill))
        .text_color(rgb(crowbar_theme::ensure_contrast(p.warning(), fill, 4.5)))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .child("May be stale")
}

pub(super) fn stale(record: &DelegateEvidence) -> bool {
    record.assigned.answer_bytes > 0
        && record
            .assigned
            .source
            .as_ref()
            .is_some_and(|s| changed(s, record).is_some())
}

fn change(source: &EvidenceSource, record: &DelegateEvidence, in_copy: bool) -> Option<&'static str> {
    let reason = changed(source, record)?;
    if !in_copy {
        return Some(reason);
    }
    let project = revision_changed(source, record) || source.folder_changed == Some(true);
    Some(match (project, source.settings_changed == Some(true)) {
        (true, true) => "The project and Lever settings changed",
        (true, false) => "The project changed",
        _ => reason,
    })
}

fn files_or_settings_change(source: &EvidenceSource, in_copy: bool) -> Option<&'static str> {
    let reason = metadata_change(source)?;
    if !in_copy || source.folder_changed != Some(true) {
        return Some(reason);
    }
    Some(if source.settings_changed == Some(true) {
        "Files in the project and Lever settings changed"
    } else {
        "Files in the project changed"
    })
}

fn headline(evidence: &DelegateEvidence, in_copy: bool) -> (String, bool) {
    let turn = recheck_target(evidence);
    if evidence.checked.is_none() && turn.source.is_some() {
        return ("Check unavailable · Try Refresh".into(), false);
    }
    let reason = turn
        .source
        .as_ref()
        .and_then(|source| change(source, evidence, in_copy));
    if let Some(reason) = reason {
        let since_its_copy = in_copy && turn.turn == evidence.assigned.turn;
        let reason = if since_its_copy {
            format!("{reason} since this copy was made")
        } else {
            reason.to_owned()
        };
        if turn.answer_bytes == 0 && since_its_copy {
            return (reason, true);
        }
        if turn.answer_bytes == 0 {
            return (format!("{reason} since turn {}", turn.turn), true);
        }
        let subject = if evidence.latest.is_some() {
            format!("Turn {}", turn.turn)
        } else {
            "This answer".into()
        };
        return (format!("{reason} · {subject} may be stale"), true);
    }
    let prefix = if evidence.latest.is_some() {
        format!("Turn {} · ", turn.turn)
    } else {
        String::new()
    };
    let Some(source) = turn.source.as_ref() else {
        return (format!("{prefix}No observation for this turn"), false);
    };
    if source.revision != evidence.revision || source.folder_changed.is_none() {
        let folder = if in_copy { "project folder" } else { "folder" };
        return (format!("{prefix}Couldn’t verify the {folder}"), true);
    }
    if source.settings_changed.is_none() {
        return (format!("{prefix}Couldn’t check Lever settings"), true);
    }
    (
        source.revision.as_deref().map_or_else(
            || {
                let place = if in_copy { " in the project" } else { "" };
                format!("{prefix}No file changes observed{place}")
            },
            |id| format!("{prefix}Revision {} · No change detected", short(id)),
        ),
        false,
    )
}

fn access_name(id: &str) -> String {
    access_label(id)
        .map(str::to_owned)
        .or_else(|| is_known_mode(id).then(|| full_mode_name(id)))
        .unwrap_or_else(|| "Access unknown".into())
}

fn short(id: &str) -> &str {
    &id[..id.floor_char_boundary(8)]
}

fn shared_path(controller: &AgentRenderSnapshot) -> Option<&str> {
    let record = controller.task_evidence.as_ref()?;
    let link = controller.state.task_parent().filter(|link| record.task == link.task)?;
    let assigned = controller
        .state
        .turns()
        .iter()
        .find(|t| t.turn == record.assigned.turn)?;
    let parent = controller
        .parent_state
        .as_ref()?
        .turns()
        .iter()
        .find(|t| t.turn == link.turn)?;
    shared_edit(assigned, parent)
}

fn shared_edit<'a>(assigned: &'a agent::Turn, parent: &agent::Turn) -> Option<&'a str> {
    use agent::types::ActState;
    let edits = parent
        .acts
        .iter()
        .filter(|a| a.kind == "edit" && a.state == ActState::Done)
        .map(|a| a.title.as_str())
        .collect::<std::collections::HashSet<_>>();
    assigned
        .acts
        .iter()
        .filter(|a| a.kind == "read" && a.state == ActState::Done)
        .map(|a| a.title.as_str())
        .find(|path| {
            path.len() <= 120
                && edits.contains(path)
                && path.rsplit('/').next().is_some_and(|name| name.contains('.'))
                && path.split('/').all(|part| {
                    !part.is_empty()
                        && !part.starts_with('.')
                        && part.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                })
        })
}

fn delivered_capture(audit: &crowbar_protocol::lever::ShareAudit) -> bool {
    crowbar_protocol::lever::share_kind_is_capture(&audit.kind) && audit.bytes > 0 && audit.mime.starts_with("image/")
}

fn work_summary(turn: &agent::Turn) -> String {
    let mut edits = 0;
    let mut commands = 0;
    let mut tests = 0;
    let mut captures = turn
        .shares
        .iter()
        .chain(turn.steered.iter().flat_map(|s| &s.shares))
        .filter(|audit| delivered_capture(audit))
        .count();
    let mut reads = 0;
    let mut failed_tests = 0;
    let mut failures = 0;
    for act in &turn.acts {
        if act.state != agent::types::ActState::Done {
            if act.state == agent::types::ActState::Failed && !act.is_share_read() && !act.is_desktop_context() {
                if matches!(act.kind.as_str(), "command" | "execute") && is_test_command(&act.title) {
                    failed_tests += 1;
                } else {
                    failures += 1;
                }
            }
            continue;
        }
        if act.is_capture() {
            if act
                .detail
                .as_deref()
                .and_then(|detail| serde_json::from_str(detail).ok())
                .as_ref()
                .is_some_and(delivered_capture)
            {
                captures += 1;
            }
        } else if !act.is_share_read() && !act.is_desktop_context() {
            match act.kind.as_str() {
                "edit" | "delete" | "move" => edits += 1,
                "command" | "execute" if is_test_command(&act.title) => tests += 1,
                "command" | "execute" => commands += 1,
                "read" | "search" => reads += 1,
                _ => {}
            }
        }
    }
    [
        (edits, "edit"),
        (tests, "test command"),
        (commands, "command"),
        (captures, "capture"),
        (reads, "read"),
        (failed_tests, "failed test command"),
        (failures, "failed act"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, label)| format!("{n} {label}{}", if n == 1 { "" } else { "s" }))
    .collect::<Vec<_>>()
    .join(" · ")
}

fn is_test_command(title: &str) -> bool {
    let mut words = title.split_ascii_whitespace();
    match words.next() {
        Some("cargo" | "go" | "npm" | "pnpm" | "bun" | "yarn") => words.next() == Some("test"),
        Some("python" | "python3") => words.next() == Some("-m") && matches!(words.next(), Some("pytest" | "unittest")),
        Some("pytest" | "jest" | "vitest") => true,
        _ => false,
    }
}

fn row() -> Div {
    div().w_full().min_w_0().flex().items_center().gap_x(px(6.))
}

fn line(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .min_w_0()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(text.into())
}

fn noted(text: String, p: Palette) -> Div {
    line(text.clone(), p).debug_selector(move || format!("evidence-note:{text}"))
}

fn field(name: &'static str, p: Palette) -> Div {
    row().child(line(name, p).flex_none().w(p.grow(96.)))
}

fn folder_line(id: &'static str, path: String, p: Palette) -> Stateful<Div> {
    line(path.clone(), p)
        .font(literal_font(p.mono))
        .text_size(p.mono.px(style::SMALL))
        .line_height(p.mono.line(18.))
        .text_ellipsis()
        .id(id)
        .debug_selector(|| id.into())
        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(path.clone(), p)).into())
}

impl AgentSurface {
    pub(super) fn evidence_action(
        &self,
        action: ThreadAction,
        text: String,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = controls::control_id(&action);
        let in_thread = !matches!(
            action,
            ThreadAction::BackFromSide
                | ThreadAction::Side { .. }
                | ThreadAction::SideChoices(_)
                | ThreadAction::Open(_)
                | ThreadAction::OpenDraft(_)
                | ThreadAction::ClearRecheck(_)
                | ThreadAction::AskPromotion(_)
                | ThreadAction::ConfirmPromotion(_)
                | ThreadAction::CancelPromotion
        );
        let click = action.clone();
        let hover = style::hover_fill(p);
        div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(text.clone())
            .aria_disabled(!enabled)
            .relative()
            .flex()
            .items_center()
            .gap(px(4.))
            .min_h(p.grow(26.))
            .px(px(3.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if enabled { link_ink(p) } else { p.muted }))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .when(enabled, |b| {
                b.tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover)))
                    .focus(style::button_focus(p))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.action(action.clone(), w, cx);
                    }))
            })
            .child(text)
            .child(self.control(id, in_thread))
    }

    fn task_observation(
        &self,
        controller: &AgentRenderSnapshot,
        record: &DelegateEvidence,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let child = state.thread()?;
        let source = record.assigned.source.as_ref()?;
        let access = access_name(&source.access);
        let home = controller.project.browse_home.as_deref();
        let copy = own_copy(state);
        let (began, observed) = if copy.is_some() {
            ("When its copy was made", "when it made this copy")
        } else {
            ("When it started", "when the task started")
        };
        let mut block = div().w_full().flex().flex_col();
        let mut revision = field(began, p).debug_selector(move || format!("evidence-began:{began}"));
        if let Some(id) = &source.revision {
            let full = id.clone();
            revision = revision.child(
                self.evidence_action(
                    ThreadAction::CopyRevision(child.into()),
                    short(id).to_string(),
                    true,
                    p,
                    cx,
                )
                .mx(px(-4.))
                .flex_none()
                .text_color(rgb(p.muted))
                .font(literal_font(p.mono))
                .text_size(p.mono.px(style::SMALL))
                .line_height(p.mono.line(18.))
                .child(icon("copy", p.muted, 13.))
                .aria_label(format!("Copy the revision Lever observed {observed}, {id}"))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(format!("Copy {full}"), p)).into()),
            );
        } else {
            revision = revision.child(line("Revision unknown", p));
        }
        block = block.child(revision.child(line(
            format!("·  {}", when(source.observed, crowbar_ui::time_format::current(cx))),
            p,
        )));
        let mut folder = field("Folder", p);
        if let Some(path) = state.cwd() {
            folder = folder.child(folder_line("evidence-folder", display_folder_path(path, home), p));
            folder = folder.child(line(format!("·  {access}"), p).flex_none());
        } else {
            folder = field("Access", p).child(line(access, p));
        }
        block = block.child(folder);
        if let Some(copy) = copy {
            let source = display_folder_path(&copy.copy_source, home);
            block = block.child(field("Copied from", p).child(folder_line("evidence-source", source, p)));
        }
        if record.checked.is_none() {
            return Some(block);
        }
        if record.revision != source.revision {
            let current = record
                .revision
                .as_deref()
                .map_or_else(|| "Revision unknown".to_string(), |now| short(now).to_string());
            block = block.child(field("Current", p).child(line(current, p).text_color(rgb(p.text))));
        }

        if source.folder_changed.is_none() {
            let what = if copy.is_some() { "Project" } else { "Folder" };
            block = block.child(noted(format!("{what} comparison unavailable"), p));
        }
        if source.settings_changed.is_none() {
            block = block.child(line("Lever settings unavailable", p));
        }
        if revision_changed(source, record)
            && let Some(reason) = files_or_settings_change(source, copy.is_some())
        {
            block = block.child(noted(reason.into(), p));
        }
        Some(block)
    }

    fn task_details(
        &self,
        controller: &AgentRenderSnapshot,
        record: &DelegateEvidence,
        short_window: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let child = state.thread()?;
        let link = state.task_parent()?;
        let enabled = state.connected() && !state.is_busy();
        let turn = record.assigned.turn;
        let parent = controller
            .parent_state
            .as_deref()
            .and_then(|parent| parent.turns().iter().find(|t| t.turn == link.turn));
        let access = tasks::access_note(
            link.access,
            state.shown_mode().as_deref().unwrap_or_default(),
            link.independent,
            state.mode_of(&link.thread),
        );
        let result = match record.outcome {
            TaskState::Done => "Done",
            TaskState::Working => "Working",
            TaskState::Starting => "Starting",
            TaskState::Interrupted => "Interrupted",
            TaskState::Refused => "Refused",
            TaskState::Stopped => "Stopped",
            TaskState::Failed => "Failed",
            TaskState::Other(_) => "Unknown",
        };
        let mut detail = div().w_full().min_w_0().flex().flex_col();
        if let Some(path) = shared_path(controller) {
            let note = format!(
                "This thread reported reading {path}. Parent turn {} reported an edit to it. Lever’s comparison cannot identify which file changed.",
                link.turn
            );
            detail = detail.child(
                div()
                    .mt(px(if short_window { 6. } else { 10. }))
                    .child(
                        line(path.to_owned(), p)
                            .font(literal_font(p.mono))
                            .text_color(rgb(p.text))
                            .text_size(p.mono.px(style::UI))
                            .line_height(p.mono.line(18.))
                            .text_ellipsis()
                            .id("evidence-path")
                            .role(Role::Label)
                            .aria_label(note.clone())
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(note.clone(), p)).into()),
                    )
                    .child(line("This thread reported a read · Parent reported an edit", p)),
            );
        }
        let mut links = div()
            .w_full()
            .mt(px(if short_window { 3. } else { 12. }))
            .mb(px(if short_window { 6. } else { 16. }))
            .flex()
            .flex_col();
        let assigned = state.turns().iter().find(|t| t.turn == turn);
        for (is_parent, label, source) in [
            (false, format!("Task turn {turn} · {result}"), assigned),
            (true, format!("Parent turn {}", link.turn), parent),
        ] {
            let available = enabled && (!is_parent || controller.parent_state.is_some());
            let summary = source.map_or_default(work_summary);
            let tone = if available { link_ink(p) } else { p.muted };
            let description = if is_parent {
                "Inspect work in the parent thread"
            } else {
                "Inspect the assignment and its work"
            };
            links = links.child(
                self.evidence_action(
                    ThreadAction::TaskSource {
                        child: child.into(),
                        target: if is_parent {
                            agent::TaskPlace::Parent
                        } else {
                            agent::TaskPlace::Assignment
                        },
                    },
                    label,
                    available,
                    p,
                    cx,
                )
                .w_full()
                .ml(px(-4.))
                .min_h(p.grow(28.))
                .aria_description(format!("{description} · {summary}"))
                .when(!summary.is_empty(), |d| {
                    d.child(line(format!("·  {summary}"), p).font_weight(FontWeight::NORMAL))
                })
                .child(div().flex_1().min_w(px(4.)))
                .child(div().flex_none().child(icon("chevron-right", tone, 13.))),
            );
        }
        detail = detail
            .child(links)
            .child(
                line(access.clone(), p)
                    .id("task-access")
                    .role(Role::Label)
                    .aria_label(access.clone())
                    .when(short_window, |line| {
                        line.text_ellipsis()
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(access.clone(), p)).into())
                    }),
            )
            .children(self.task_observation(controller, record, p, cx));
        if let Some(follow) = &record.latest {
            let text = follow.source.as_ref().map_or_else(
                || "No observation".into(),
                |src| {
                    let revision = src.revision.as_deref().map_or("Revision unknown", short);
                    format!(
                        "{revision} · {}",
                        change(src, record, own_copy(state).is_some()).unwrap_or(
                            if src.folder_changed == Some(false)
                                && src.settings_changed == Some(false)
                                && src.revision == record.revision
                            {
                                "No change detected"
                            } else {
                                "Check incomplete"
                            }
                        )
                    )
                },
            );
            detail = detail.child(line(format!("Follow-up {} · {text}", follow.turn), p));
        }
        if record.assigned.answer_bytes > RESULT_EXCERPT_BYTES as u64 && record.outcome == TaskState::Done {
            detail = detail.child(line("Only an excerpt of this answer fits in the parent.", p));
        }
        let text = match record.checked {
            Some(at) => when(at, crowbar_ui::time_format::current(cx)),
            None => "Unavailable".into(),
        };
        let caption = if controller.checking_evidence {
            "Refreshing…"
        } else {
            "Refresh"
        };
        let scope = match record.assigned.source.as_ref().and_then(|s| s.entries) {
            Some(n) => format!("Compare file metadata ({n} entries at assignment) and Lever settings"),
            None => "Check the revision, file metadata and Lever settings".into(),
        };
        Some(
            detail.child(
                field("Last checked", p).child(line(text, p)).child(
                    self.evidence_action(
                        ThreadAction::CheckEvidence(child.into()),
                        caption.into(),
                        enabled && !controller.checking_evidence,
                        p,
                        cx,
                    )
                    .aria_description(scope.clone())
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(scope.clone(), p)).into()),
                ),
            ),
        )
    }

    pub(super) fn task_evidence(
        &self,
        controller: &AgentRenderSnapshot,
        short_window: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let link = state.task_parent()?;
        let child = state.thread()?;
        let enabled = state.connected() && !state.is_busy();
        let evidence = controller.task_evidence.as_deref().filter(|e| e.task == link.task);
        if controller.waits_for_delegates() || evidence.is_none() && !controller.may_have_evidence() {
            return None;
        }
        let (title, caution) = if !state.connected() {
            ("Offline · Check on reconnect".into(), false)
        } else if controller.checking_evidence && evidence.is_none() {
            ("Checking the folder…".into(), false)
        } else {
            evidence.map_or_else(
                || ("Evidence unavailable".into(), false),
                |evidence| headline(evidence, own_copy(state).is_some()),
            )
        };
        let observed = evidence
            .filter(|e| e.checked.is_some())
            .and_then(|e| recheck_target(e).source.as_ref());
        let fill = if caution { warning_fill(p) } else { style::block_fill(p) };
        let (symbol, color) = if !state.connected() {
            ("clock", p.muted)
        } else if caution {
            ("alert", crowbar_theme::ensure_contrast(p.warning(), fill, 4.5))
        } else if observed.is_some_and(|s| s.revision.is_some()) {
            ("check", p.success())
        } else if observed.is_some() {
            ("folder", p.muted)
        } else {
            ("clock", p.muted)
        };
        let expanded = controller.task_details;
        let lead = evidence
            .filter(|_| short_window && expanded)
            .map(recheck_target)
            .and_then(|target| state.turns().iter().find(|t| t.turn == target.turn))
            .filter(|t| t.answer.len() > 96)
            .and_then(|t| t.finding_excerpt().map(|text| (t.turn, text)));
        let mut panel = div()
            .w_full()
            .rounded(px(style::RADIUS_M))
            .bg(rgb(fill))
            .px(px(12.))
            .py(px(if short_window { 8. } else { 12. }))
            .flex()
            .flex_col()
            .gap(px(3.))
            .when_some(lead, |d, (turn, lead)| {
                d.child(
                    row()
                        .justify_between()
                        .mb(px(5.))
                        .child(
                            line(format!("“{lead}”"), p)
                                .text_color(rgb(p.text))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_ellipsis()
                                .id("review-quote")
                                .role(Role::Label)
                                .aria_label(format!("Answer excerpt from turn {turn}. {lead}")),
                        )
                        .child(
                            self.evidence_action(
                                ThreadAction::TaskSource {
                                    child: child.into(),
                                    target: agent::TaskPlace::Answer,
                                },
                                "Jump to answer".into(),
                                enabled,
                                p,
                                cx,
                            )
                            .flex_none()
                            .child(icon("arrow-up", link_ink(p), 12.)),
                        ),
                )
            })
            .child(
                div()
                    .id("review-freshness")
                    .role(Role::Label)
                    .aria_label(title.clone())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color))
                    .child(div().flex_none().child(icon(symbol, color, 15.)))
                    .child(div().flex_1().min_w_0().child(title)),
            );
        let clear =
            controller.draft.is_empty() && controller.staged_quotes.is_empty() && controller.pending_ask.is_none();
        let mut actions = row().ml(px(-4.)).justify_between().flex_wrap().mt(px(2.));
        if let Some(record) = evidence {
            actions = actions.child(
                self.evidence_action(
                    ThreadAction::TaskDetails(child.into()),
                    if expanded { "Hide evidence" } else { "Show evidence" }.into(),
                    true,
                    p,
                    cx,
                )
                .aria_expanded(expanded)
                .flex_row_reverse()
                .gap(px(6.))
                .child(disclosure_icon(expanded, link_ink(p))),
            );
            if !controller.confirm_promotion && !state.can_stop() && !record.outcome.is_active() && clear {
                let tip = format!(
                    "Edit a message to this thread about turn {} before sending",
                    recheck_target(record).turn
                );
                let action = ThreadAction::DraftRecheck(child.into());
                let available = enabled && state.can_send();
                let recheck = if caution {
                    self.primary_button("draft-recheck", "Draft recheck", action, available, p, cx)
                } else {
                    self.evidence_action(action, "Draft recheck".into(), available, p, cx)
                };
                actions = actions.child(
                    recheck
                        .aria_description(tip.clone())
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into()),
                );
            } else if !controller.confirm_promotion && !controller.draft.is_empty() && controller.pending_ask.is_none()
            {
                actions = actions.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icon("check", p.muted, 13.))
                        .child(line("Draft in composer", p)),
                );
            }
        } else if enabled && !controller.checking_evidence {
            actions = actions.child(self.evidence_action(
                ThreadAction::CheckEvidence(child.into()),
                "Try again".into(),
                true,
                p,
                cx,
            ));
        } else {
            return Some(panel);
        }
        panel = panel.child(actions);
        if expanded && let Some(record) = evidence {
            panel = panel.children(self.task_details(controller, record, short_window, p, cx));
        }
        Some(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::{shared_edit, work_summary};
    use crate::agent;
    use crate::agent::types::ActState;
    use crate::agent::wire::parse_agent_event;
    use serde_json::json;

    #[test]
    fn evidence_keeps_text_and_links_readable_on_the_warning_surface() {
        for theme in crowbar_theme::builtin_themes() {
            let p = super::Palette::from_colors(&theme.colors);
            let fill = super::warning_fill(p);
            for ink in [p.text, p.muted, super::link_ink(p)] {
                let ratio = crowbar_theme::contrast_ratio(ink, fill);
                assert!(ratio >= 4.5, "{} {ink:#08x} on {fill:#08x} gives {ratio:.2}", theme.id);
            }
        }
    }

    #[test]
    fn an_unknown_revision_or_incomplete_comparison_never_certifies_the_answer() {
        let mut report: super::DelegateEvidence = serde_json::from_value(json!({
            "task":"t","outcome":"done","assigned":{"turn":1,"answer_bytes":9}
        }))
        .unwrap();
        assert_eq!(super::headline(&report, false).0, "No observation for this turn");
        report.assigned.source = Some(
            serde_json::from_value(json!({
                "observed":2,"access":"read-only+never","folder_changed":false,"settings_changed":false
            }))
            .unwrap(),
        );
        assert_eq!(super::headline(&report, false).0, "Check unavailable · Try Refresh");
        report.checked = Some(3);
        assert_eq!(super::headline(&report, false).0, "No file changes observed");
        report.revision = Some("12".repeat(20));
        assert_eq!(super::headline(&report, false).0, "Couldn’t verify the folder");
        report.assigned.source.as_mut().unwrap().revision = report.revision.clone();
        assert_eq!(
            super::headline(&report, false).0,
            "Revision 12121212 · No change detected"
        );
        report.assigned.source.as_mut().unwrap().settings_changed = None;
        assert_eq!(super::headline(&report, false).0, "Couldn’t check Lever settings");
        report.assigned.source.as_mut().unwrap().folder_changed = None;
        assert_eq!(super::headline(&report, false).0, "Couldn’t verify the folder");
        report.revision = Some("34".repeat(20));
        assert!(super::stale(&report));
        report.latest = Some(crowbar_protocol::lever::EvidenceTurn {
            turn: 2,
            answer_bytes: 7,
            source: None,
        });
        assert_eq!(
            super::headline(&report, false).0,
            "Revision changed · Turn 1 may be stale"
        );
        let source = report.assigned.source.as_mut().unwrap();
        source.settings_changed = Some(true);
        source.folder_changed = Some(true);
        assert_eq!(super::metadata_change(source), Some("Files and settings changed"));
        report.revision = None;
        assert!(!super::revision_changed(
            report.assigned.source.as_ref().unwrap(),
            &report
        ));
        assert_eq!(
            super::headline(&report, false).0,
            "Files and settings changed · Turn 1 may be stale"
        );
    }

    #[test]
    fn evidence_names_the_access_of_every_harness() {
        for (id, name) in [
            ("read-only+never", "Read only"),
            ("full-access", "Full access"),
            ("ask-first", "Ask first"),
            ("", "Access unknown"),
            ("a-mode-from-tomorrow", "Access unknown"),
        ] {
            assert_eq!(super::access_name(id), name, "{id}");
        }
    }

    #[test]
    fn evidence_of_a_copy_says_what_changed_in_the_project_and_since_when() {
        let same = "ab".repeat(20);
        let other = "cd".repeat(20);
        let stale = "may be stale";
        let copy = "since this copy was made";
        for (revision, folder, settings, what, in_folder) in [
            (
                &other,
                false,
                false,
                Some("The project changed"),
                Some("Revision changed"),
            ),
            (&same, true, false, Some("The project changed"), Some("Files changed")),
            (
                &same,
                true,
                true,
                Some("The project and Lever settings changed"),
                Some("Files and settings changed"),
            ),
            (
                &other,
                false,
                true,
                Some("The project and Lever settings changed"),
                Some("Revision changed"),
            ),
            (
                &same,
                false,
                true,
                Some("Lever settings changed"),
                Some("Lever settings changed"),
            ),
            (&same, false, false, None, None),
        ] {
            let turn = |turn: u64, bytes: u64| {
                json!({"turn":turn,"answer_bytes":bytes,"source":{"observed":1,
                "access":"full-access","revision":same,"folder_changed":folder,"settings_changed":settings}})
            };
            let clean = json!({"turn":1,"answer_bytes":9,"source":{"observed":1,"access":"full-access",
                "revision":revision,"folder_changed":false,"settings_changed":false}});
            let report = |assigned, latest: serde_json::Value| -> super::DelegateEvidence {
                serde_json::from_value(json!({"task":"t","outcome":"done","checked":12,"revision":revision,
                    "assigned":assigned,"latest":latest}))
                .unwrap()
            };
            let none = serde_json::Value::Null;
            let Some((what, in_folder)) = what.zip(in_folder) else {
                let quiet = super::headline(&report(turn(1, 9), none), true);
                assert_eq!(quiet, ("Revision abababab · No change detected".into(), false));
                continue;
            };
            for (report, own, shared) in [
                (
                    report(turn(1, 9), none.clone()),
                    format!("{what} {copy} · This answer {stale}"),
                    format!("{in_folder} · This answer {stale}"),
                ),
                (
                    report(turn(1, 0), none),
                    format!("{what} {copy}"),
                    format!("{in_folder} since turn 1"),
                ),
                (
                    report(turn(1, 9), turn(2, 9)),
                    format!("{what} {copy} · Turn 1 {stale}"),
                    format!("{in_folder} · Turn 1 {stale}"),
                ),
                (
                    report(clean, turn(2, 9)),
                    format!("{what} · Turn 2 {stale}"),
                    format!("{in_folder} · Turn 2 {stale}"),
                ),
            ] {
                assert_eq!(super::headline(&report, true), (own, true));
                assert_eq!(super::headline(&report, false), (shared, true));
            }
        }
    }

    #[test]
    fn task_evidence_identifies_the_compared_turn_after_another_answer() {
        let report:super::DelegateEvidence=serde_json::from_value(json!({
            "task":"t","outcome":"done","checked":12,"revision":"ab".repeat(20),
            "assigned":{"turn":1,"answer_bytes":9,"source":{"observed":1,"access":"read-only+never","revision":"ab".repeat(20),"folder_changed":false,"settings_changed":false}},
            "latest":{"turn":2,"answer_bytes":12,"source":{"observed":2,"access":"read-only+never","revision":"cd".repeat(20),"folder_changed":true,"settings_changed":false}}
        })).unwrap();
        let (headline, caution) = super::headline(&report, false);
        assert!(caution && headline.contains("Turn 2 may be stale"), "{headline}");
    }

    #[test]
    fn task_evidence_does_not_mark_a_missing_answer_stale() {
        let mut report: super::DelegateEvidence = serde_json::from_value(json!({
            "task":"t","outcome":"stopped","checked":12,
            "assigned":{"turn":1,"answer_bytes":0,"source":{"observed":1,"access":"read-only+never","folder_changed":true,"settings_changed":false}}
        })).unwrap();
        assert!(!super::stale(&report));
        assert_eq!(super::headline(&report, false).0, "Files changed since turn 1");
        report.latest = Some(serde_json::from_value(json!({
            "turn":2,"answer_bytes":9,"source":{"observed":2,"access":"read-only+never","folder_changed":false,"settings_changed":false}
        })).unwrap());
        assert_eq!(super::headline(&report, false).0, "Turn 2 · No file changes observed");
        report.assigned.source = None;
        report.checked = None;
        assert_eq!(super::headline(&report, false).0, "Check unavailable · Try Refresh");
    }

    #[test]
    fn delegate_work_counts_only_delivered_capture_audits() {
        let delivered = json!({"kind":"window","bytes":190,"mime":"image/png"});
        let unchanged = json!({"kind":"display","bytes":0,"mime":"unchanged"});
        let Some(agent::AgentEvent::Resumed(history)) = parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","turns":[
                {"turn":1,"message":"Inspect","acts":[
                    {"act":"a","kind":"other","title":"capture_window","state":"done"},
                    {"act":"b","kind":"other","title":"capture_display","state":"done","detail":unchanged.to_string()},
                    {"act":"c","kind":"other","title":"capture_window","state":"failed","detail":delivered.to_string()},
                    {"act":"d","kind":"other","title":"capture_window","state":"done","detail":"unavailable"}]},
                {"turn":2,"message":"Inspect again","shares":[delivered,unchanged,{"kind":"clipboard","mime":"text/plain","bytes":42}],
                 "steered":[{"text":"Include the display","at":0,"shares":[{"kind":"display","bytes":120,"mime":"image/jpeg"}]}],
                 "acts":[{"act":"e","kind":"other","title":"capture_window","state":"done","detail":delivered.to_string()}]}]
        })) else {
            panic!()
        };
        assert!(work_summary(&history.turns[0]).is_empty());
        assert_eq!(work_summary(&history.turns[1]), "3 captures");
    }

    #[test]
    fn delegate_work_surfaces_only_a_project_path_recorded_in_both_turns() {
        let Some(agent::AgentEvent::Resumed(mut history)) = parse_agent_event(&json!({
            "reply":"resumed","thread":"child","turns":[
                {"turn":1,"message":"Review","acts":[
                    {"act":"a","kind":"read","title":"lib/retry.rs","state":"done"},
                    {"act":"b","kind":"command","title":"cargo test --locked","state":"done"},
                    {"act":"c","kind":"other","title":"capture_window","state":"done"},
                    {"act":"d","kind":"other","title":"capture_window","state":"failed"},
                    {"act":"e","kind":"other","title":"read_clipboard","state":"done","detail":"private"},
                    {"act":"f","kind":"command","title":"pytest","state":"failed"}]},
                {"turn":2,"message":"Edit","acts":[{"act":"edit","kind":"edit","title":"lib/retry.rs","state":"done"}]}]
        })) else {
            panic!()
        };
        let (assigned, parent) = history.turns.split_at_mut(1);
        let assigned = &mut assigned[0];
        let parent = &mut parent[0];
        assert_eq!(
            work_summary(assigned),
            "1 test command · 1 read · 1 failed test command"
        );
        assert_eq!(shared_edit(assigned, parent), Some("lib/retry.rs"));
        parent.acts[0].state = ActState::Failed;
        assert!(shared_edit(assigned, parent).is_none());
        parent.acts[0].state = ActState::Done;
        for label in [
            "/other/private.txt",
            "../outside.txt",
            "report\nnotes.txt",
            "read text",
            ".env",
            "src/.hidden/key",
        ] {
            assigned.acts[0].title = label.into();
            parent.acts[0].title = label.into();
            assert!(shared_edit(assigned, parent).is_none());
        }
    }
}
