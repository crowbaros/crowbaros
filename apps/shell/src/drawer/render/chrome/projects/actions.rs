use super::*;
use crate::agent::types::{SavedAction, plain_output};
use crate::agent::{AgentEffect, AgentState, FocusTarget};
use crate::drawer::review_gate::{Reading, Sheet};
use crate::model::{ActionRun, Scripts, run_action, stop_action};
use crowbar_protocol::lever::ProjectScriptStatus;
use std::sync::Arc;

const LINE_SPARE: Pixels = px(3.);

fn review(action: &Arc<SavedAction>, copy: Option<&str>) -> ThreadAction {
    ThreadAction::ReviewAction {
        action: action.clone(),
        copy: copy.map(str::to_owned),
    }
}

fn check_row(name: &str, detail: &str) -> ProjectItem {
    ProjectItem {
        glyph: "refresh",
        name: name.into(),
        detail: detail.into(),
        folder_key: None,
        pick: Pick::Check,
    }
}

fn thread_copy<'a>(project: &ProjectSummary, action: &SavedAction, state: &'a AgentState) -> Option<&'a str> {
    let thread = state
        .open_thread_summary()
        .filter(|thread| thread.project.as_ref() == Some(&project.id))?;
    let copy = thread.copy.as_deref()?;
    let elsewhere = copy.copy_source != action.folder
        && std::iter::once(&project.primary)
            .chain(&project.folders)
            .any(|folder| *folder == copy.copy_source);
    (!elsewhere).then_some(copy.copy_path.as_str())
}

fn latest<'a>(scripts: &'a Scripts, project: &str, script: &str) -> Option<&'a Arc<SavedAction>> {
    scripts
        .saved
        .iter()
        .find(|saved| saved.project == project && saved.script_id == script)
}

pub(super) fn in_project(
    project: &ProjectSummary,
    state: &AgentState,
    scripts: &Scripts,
    home: Option<&str>,
) -> Vec<ProjectItem> {
    let id = project.id.as_str();
    let runs = scripts.in_project(id).map(|entry| {
        action(
            "terminal",
            &format!("{} · {}", entry.run.name, entry.state()),
            &display_folder_path(&entry.run.cwd, home),
            ThreadAction::ViewRun(entry.key),
        )
    });
    let mut items: Vec<_> = runs
        .chain(scripts.saved.iter().filter(|saved| saved.project == id).map(|saved| {
            action(
                "play",
                &saved.name,
                &saved.command,
                review(saved, thread_copy(project, saved, state)),
            )
        }))
        .collect();
    if scripts.failed && !scripts.loading {
        items.push(check_row("Try again", "Could not read this project’s actions"));
    } else if items.is_empty() && !scripts.loading {
        items.push(action(
            "gear",
            "Set up actions",
            "Name a command to run in this project",
            ThreadAction::project_settings(id),
        ));
    }
    items
}

fn review_items(
    saved: &Arc<SavedAction>,
    copy: Option<&str>,
    scripts: &Scripts,
    unread: bool,
    home: Option<&str>,
) -> Vec<ProjectItem> {
    if scripts.loading {
        return Vec::new();
    }
    if scripts.failed {
        return vec![check_row("Try again", "Read the project’s actions again")];
    }
    if !scripts.current(saved) {
        return latest(scripts, &saved.project, &saved.script_id)
            .map(|current| {
                action(
                    "refresh",
                    "Review again",
                    "Check the saved command and folder",
                    review(current, copy),
                )
            })
            .into_iter()
            .collect();
    }
    let place = display_folder_path(saved.destination(copy), home);
    let mut items = vec![match scripts.active(saved, copy) {
        Some(entry) => action(
            "terminal",
            "Show the running action",
            &place,
            ThreadAction::ViewRun(entry.key),
        ),
        None if !saved.offers(copy) => check_row("Check again", &place),
        None => ProjectItem {
            glyph: if unread { "chevron-down" } else { "play" },
            name: if unread { "Read the rest first" } else { "Run action" }.into(),
            detail: place,
            folder_key: None,
            pick: Pick::Run,
        },
    }];
    if copy.is_some() {
        items.push(action(
            "folder",
            "Use the project folder",
            &display_folder_path(&saved.folder, home),
            review(saved, None),
        ));
    }
    items.extend(
        saved
            .copies
            .iter()
            .filter(|other| Some(other.path.as_str()) != copy)
            .map(|other| {
                let name = other.branch.as_ref().map_or_else(
                    || "Use a separate copy".into(),
                    |branch| format!("Use the copy on {branch}"),
                );
                action(
                    "copy",
                    &name,
                    &display_folder_path(&other.path, home),
                    review(saved, Some(&other.path)),
                )
            }),
    );
    items
}

fn run_items(entry: &ActionRun, scripts: &Scripts) -> Vec<ProjectItem> {
    let run = &entry.run;
    let mut items = Vec::new();
    if entry.active() {
        items.push(ProjectItem {
            glyph: "stop",
            name: if entry.stopping { "Stopping…" } else { "Stop action" }.into(),
            detail: "Files it already changed stay changed".into(),
            folder_key: None,
            pick: Pick::Stop(entry.key),
        });
    }
    let newer = scripts.newer(entry.key);
    items.extend(newer.map(|newer| {
        let latest = ThreadAction::ViewRun(newer.key);
        action("terminal", "Show the latest run", newer.state(), latest)
    }));
    if !entry.active()
        && !newer.is_some_and(ActionRun::active)
        && !run.setup
        && let Some(saved) = latest(scripts, &run.project, &run.script_id)
    {
        items.push(action(
            "refresh",
            "Run again",
            "Review the command and folder first",
            review(saved, (run.cwd != saved.folder).then_some(run.cwd.as_str())),
        ));
    }
    items.push(action(
        "folder",
        "Project details",
        "See its folders and other actions",
        ThreadAction::InspectProject(run.project.clone()),
    ));
    items
}

pub(super) fn items(proj: &ProjectFormState, scripts: &Scripts, unread: bool) -> Vec<ProjectItem> {
    let home = proj.browse_home.as_deref();
    match &proj.panel {
        ProjectPanel::Action { action, copy } => review_items(action, copy.as_deref(), scripts, unread, home),
        ProjectPanel::Run(key) => scripts
            .run(*key)
            .map_or_else(Vec::new, |entry| run_items(entry, scripts)),
        _ => Vec::new(),
    }
}

pub(super) fn title(panel: &ProjectPanel, scripts: &Scripts) -> Option<String> {
    match panel {
        ProjectPanel::Action { action, .. } => Some(format!("Run {}?", action.name)),
        ProjectPanel::Run(key) => Some(
            scripts
                .run(*key)
                .map_or("Project action".into(), |e| e.run.name.clone()),
        ),
        _ => None,
    }
}

fn note(text: String, color: u32, p: Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(color))
        .child(text)
}

fn literal(text: String, p: Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .font(literal_font(p.mono))
        .text_size(p.mono.px(style::SMALL))
        .line_height(p.mono.line(18.))
        .text_color(rgb(p.text))
        .child(text)
}

fn output(id: &'static str, label: &str, text: &str, truncated: bool, p: Palette) -> Option<Stateful<Div>> {
    let text = plain_output(text);
    if text.is_empty() {
        return None;
    }
    let label = if truncated {
        format!("{label} · Only the first 32 KB is kept")
    } else {
        label.to_owned()
    };
    Some(
        div()
            .id(id)
            .role(Role::Group)
            .aria_label(format!("{label}\n{text}"))
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(note(label, p.muted, p))
            .child(
                literal(text, p)
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(style::block_fill(p))),
            ),
    )
}

pub(super) fn summary(
    proj: &ProjectFormState,
    state: &AgentState,
    scripts: &Scripts,
    room: Pixels,
    p: Palette,
) -> Option<Stateful<Div>> {
    match &proj.panel {
        ProjectPanel::Action { action, copy } => {
            let lines = action.review(copy.as_deref());
            let ready = scripts.current(action) && action.offers(copy.as_deref());
            let blocked = !ready && !scripts.loading;
            let says = if ready {
                "It runs once with your access and can change files outside this folder."
            } else if scripts.loading {
                "Checking action…"
            } else if scripts.failed {
                "Could not check this action. Try again before running it."
            } else if scripts.current(action) {
                "This action can’t run in this folder now. The folder may have moved or changed branch, or the action may use a different one. Check again or choose another folder."
            } else if latest(scripts, &action.project, &action.script_id).is_some() {
                "This action or its project changed. Review it again before running it."
            } else {
                "This action is no longer available. Check the project’s actions."
            };
            Some(
                summary_card("project-action-review", Vec::new(), room, p)
                    .aria_label(format!("{}\n{says}", lines.join("\n")))
                    .when(blocked, |card| card.child(note(says.into(), p.text, p)))
                    .children(lines.into_iter().map(|line| literal(line, p)))
                    .when(!blocked, |card| card.child(note(says.into(), p.muted, p))),
            )
        }
        ProjectPanel::Run(key) => {
            let run = &scripts.run(*key)?.run;
            let thread = run
                .thread_id
                .as_deref()
                .and_then(|id| state.threads().iter().find(|row| row.thread == id))
                .map(|row| format!("Thread · {}", rows::row_title_or_untitled(&row.title)));
            let lines = [
                thread,
                Some(format!("Folder · {}", run.cwd)),
                Some(format!("Command · {}", run.command)),
            ];
            let streams = [
                output(
                    "action-output",
                    "Output · Not saved",
                    &run.stdout,
                    run.stdout_truncated,
                    p,
                ),
                output(
                    "action-errors",
                    "Error output · Not saved",
                    &run.stderr,
                    run.stderr_truncated,
                    p,
                ),
            ];
            let quiet = streams.iter().all(Option::is_none).then(|| {
                let says = match (run.status.finished(), run.stdout.is_empty() && run.stderr.is_empty()) {
                    (_, false) => "No readable output.",
                    (true, true) => "No output.",
                    (false, true) => "Waiting for output…",
                };
                note(says.into(), p.muted, p)
                    .id("action-quiet")
                    .role(Role::Label)
                    .aria_label(says)
            });
            Some(
                summary_card("project-action-output", Vec::new(), room, p)
                    .aria_label(lines.iter().flatten().cloned().collect::<Vec<_>>().join("\n"))
                    .children(lines.into_iter().flatten().map(|line| literal(line, p)))
                    .children(streams.into_iter().flatten())
                    .children(quiet),
            )
        }
        _ => None,
    }
}

fn outcome(entry: &ActionRun) -> String {
    let run = &entry.run;
    let mut parts = vec![entry.state().to_owned()];
    if run.setup {
        parts.push("Copy setup".into());
    }
    if entry.failure.is_none() && run.elapsed_ms >= 1000 {
        parts.push(agent::format_elapsed((run.elapsed_ms / 1000) as i64));
    }
    if entry.failure.is_none() && run.status != ProjectScriptStatus::Succeeded {
        parts.extend(run.exit_code.map(|code| format!("Exit code {code}")));
        parts.extend(run.signal.map(|signal| format!("Signal {signal}")));
    }
    parts.join(" · ")
}

fn tone(entry: &ActionRun, p: Palette) -> (&'static str, u32) {
    match entry.run.status {
        _ if entry.failure.is_some() => ("alert", p.danger()),
        ProjectScriptStatus::Starting | ProjectScriptStatus::Running => ("terminal", p.text),
        ProjectScriptStatus::Succeeded => ("check", p.text),
        ProjectScriptStatus::Stopped => ("stop", p.muted),
        ProjectScriptStatus::Failed | ProjectScriptStatus::TimedOut => ("alert", p.danger()),
    }
}

pub(super) fn progress(proj: &ProjectFormState, scripts: &Scripts, p: Palette) -> Option<Div> {
    let ProjectPanel::Run(key) = proj.panel else {
        return None;
    };
    let Some(entry) = scripts.run(key) else {
        return Some(div().px(px(14.)).py(px(8.)).child(note(
            "This result is no longer kept. Check the project’s files.".into(),
            p.muted,
            p,
        )));
    };
    let (glyph, color) = tone(entry, p);
    let diagnostic = entry.diagnostic().map(str::to_owned);
    Some(
        div()
            .flex_none()
            .px(px(14.))
            .pb(px(6.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id("action-status")
                    .role(Role::Status)
                    .aria_label(outcome(entry))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(20.))
                    .text_color(rgb(color))
                    .child(icon(glyph, color, 14.).flex_none())
                    .child(div().min_w_0().font(tabular_font(p.interface)).child(outcome(entry))),
            )
            .when_some(diagnostic, |status, says| {
                status.child(
                    note(says.clone(), p.text, p)
                        .id("action-diagnostic")
                        .role(Role::Alert)
                        .aria_label(says)
                        .max_h(p.grow(90.))
                        .overflow_y_scroll(),
                )
            }),
    )
}

fn sheet(surface: &AgentSurface, w: &Window, cx: &App) -> Sheet {
    let p = surface.palette(cx);
    Sheet {
        panel: surface.model.read(cx).agent.project().panel.clone(),
        room: w.viewport_size(),
        faces: [p.mono, p.interface],
    }
}

pub(super) fn reading(surface: &AgentSurface, w: &Window, cx: &App) -> Reading {
    surface.project_row.gate.reading(&sheet(surface, w, cx))
}

pub(super) fn press(surface: &mut AgentSurface, w: &Window, cx: &Context<AgentSurface>) {
    let sheet = sheet(surface, w, cx);
    surface.project_row.gate.press(&sheet, cx.background_executor().now());
}

pub(super) fn end_mark(surface: &AgentSurface, w: &Window, cx: &Context<AgentSurface>) -> Canvas<()> {
    let sheet = sheet(surface, w, cx);
    let view = cx.weak_entity();
    canvas(
        move |bounds, w, cx| {
            let screen = Bounds::new(Point::default(), w.viewport_size());
            let end = screen.intersect(&w.content_mask().bounds).bottom() + LINE_SPARE;
            let now = cx.background_executor().now();
            let changed = view.update(cx, |this, _| {
                this.project_row.gate.laid_out(sheet, bounds.bottom() <= end, now)
            });
            if changed.is_ok_and(|changed| changed) {
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    )
    .flex_none()
    .w_full()
    .h_0()
    .mt(px(-6.))
}

pub(super) fn follow_output(surface: &AgentSurface) {
    let scroll = surface.project_review_scroll();
    if scroll.max_offset().y + scroll.offset().y <= px(8.) {
        scroll.scroll_to_bottom();
    }
}

pub(super) fn run_reviewed(surface: &mut AgentSurface, w: &mut Window, cx: &mut Context<AgentSurface>) {
    let ProjectPanel::Action { action, copy } = surface.model.read(cx).agent.project().panel.clone() else {
        return;
    };
    let sheet = sheet(surface, w, cx);
    match surface.project_row.gate.release(&sheet) {
        Reading::Unmeasured => {}
        Reading::Partial => {
            surface.scroll_project_review("pagedown", cx);
        }
        Reading::Whole => {
            if let Ok(key) = run_action(&surface.model, &action, copy.as_deref(), cx) {
                surface.action(ThreadAction::ViewRun(key), w, cx);
            }
        }
    }
    cx.notify();
}

pub(super) fn check(surface: &AgentSurface, cx: &App) {
    let _ = surface
        .model
        .read(cx)
        .tx
        .send(crate::events::Event::CheckProjectActions);
}

pub(super) fn stop(surface: &mut AgentSurface, key: u64, w: &Window, cx: &mut Context<AgentSurface>) {
    let sheet = sheet(surface, w, cx);
    if surface.project_row.gate.release(&sheet) != Reading::Unmeasured {
        stop_action(&surface.model, key, cx);
        cx.notify();
    }
}

pub(in crate::drawer::render) fn action_notice(
    surface: &AgentSurface,
    controller: &AgentRenderSnapshot,
    p: Palette,
    cx: &mut Context<AgentSurface>,
) -> Option<Div> {
    let m = surface.model.read(cx);
    let state = &controller.state;
    let project = state
        .open_thread_project()
        .or_else(|| state.draft_project().map(|project| project.id.as_str()));
    let (entry, more) = m.scripts.notice(state.list_view(), state.thread(), project)?;
    let (key, active, can_stop) = (entry.key, entry.active(), entry.can_stop());
    let name = entry.run.name.clone();
    let (glyph, color) = tone(entry, p);
    let spoken = format!("{name} · {}", entry.state());
    let others = if more > 0 {
        format!(" · {more} more")
    } else {
        String::new()
    };
    let label = format!("{name} · {}{others}", outcome(entry));
    let details = m.agent.can_open_project_panel();
    let (icon_name, says, enabled) = if active {
        ("stop", format!("Stop {name}"), can_stop)
    } else {
        ("close", format!("Dismiss {name}"), true)
    };
    let end = activate_button(
        style::icon_button("action-notice-end", icon_name, says, enabled, p).child(tracked(
            &surface.frame,
            if active { "stop-action" } else { "dismiss-action" }.into(),
            false,
        )),
        move |this, w, cx| {
            if active {
                stop_action(&this.model, key, cx);
                cx.notify();
                return;
            }
            this.model.update(cx, |m, _| m.scripts.see(key));
            let target = if this.model.read(cx).agent.state().list_view() {
                FocusTarget::List
            } else {
                FocusTarget::Composer
            };
            this.apply_effects(vec![AgentEffect::Focus(target)], Some(w), cx);
        },
        cx,
    );
    Some(
        div()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(p.interface.px(style::SMALL))
            .child(icon(glyph, color, 14.).flex_none())
            .child(
                div()
                    .id("action-notice")
                    .role(Role::Status)
                    .aria_label(spoken)
                    .flex_1()
                    .min_w_0()
                    .font(tabular_font(p.interface))
                    .text_color(rgb(p.muted))
                    .text_ellipsis()
                    .child(label),
            )
            .child(
                surface
                    .button("action-details", "Details", ThreadAction::ViewRun(key), details, p, cx)
                    .flex_none()
                    .aria_label(format!("Details of {name}")),
            )
            .child(end.flex_none()),
    )
}
