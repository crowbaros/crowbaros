use super::super::super::controls::scroll_panel;
use super::*;
use crate::agent::types::{SavedAction, plain_output};
use crate::agent::{AgentEffect, AgentState, FocusTarget};
use crate::drawer::review_gate::{Reading, Sheet, View, rested};
use crate::drawer::run_output::{Place, Shown, at_end};
use crate::model::{ActionRun, Scripts, run_action, stop_action};
use crowbar_protocol::lever::{ProjectCopy, ProjectScriptStatus};
use std::sync::Arc;

pub(super) const TIGHT_BELOW: f32 = 360.;
pub(super) const TIGHT_RUN_BELOW: f32 = 440.;
const LITERAL_LINE: f32 = 18.;
const STREAM_GAP: f32 = 6.;
const OUTPUT_INSET: f32 = 6.;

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

#[derive(Clone, Copy)]
pub(super) struct WorkingCopy<'a> {
    project: &'a str,
    source: &'a str,
    path: &'a str,
}

pub(super) fn working_copy<'a>(state: &'a AgentState, draft: Option<&'a ProjectCopy>) -> Option<WorkingCopy<'a>> {
    if let Some(draft) = draft {
        return Some(WorkingCopy {
            project: &draft.project,
            source: &draft.source.path,
            path: &draft.working.path,
        });
    }
    let thread = state.open_thread_summary()?;
    let copy = thread.copy.as_deref()?;
    Some(WorkingCopy {
        project: thread.project.as_deref()?,
        source: &copy.copy_source,
        path: &copy.copy_path,
    })
}

impl<'a> WorkingCopy<'a> {
    fn of(self, project: &ProjectSummary, action: &SavedAction) -> Option<&'a str> {
        let elsewhere = self.source != action.folder
            && std::iter::once(&project.primary)
                .chain(&project.folders)
                .any(|folder| folder == self.source);
        (self.project == project.id && !elsewhere).then_some(self.path)
    }
}

fn latest<'a>(scripts: &'a Scripts, project: &str, script: &str) -> Option<&'a Arc<SavedAction>> {
    scripts
        .saved
        .iter()
        .find(|saved| saved.project == project && saved.script_id == script)
}

pub(super) fn in_project(
    project: &ProjectSummary,
    copy: Option<WorkingCopy<'_>>,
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
                review(saved, copy.and_then(|copy| copy.of(project, saved))),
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
    reading: Reading,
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
        None => {
            let (glyph, name, detail) = match reading {
                Reading::TooSmall => (
                    "chevron-down",
                    "Read the rest first",
                    "Make the drawer or window larger".into(),
                ),
                Reading::Partial => ("chevron-down", "Read the rest first", place),
                Reading::Unmeasured | Reading::Whole => ("play", "Run action", place),
            };
            ProjectItem {
                glyph,
                name: name.into(),
                detail,
                folder_key: None,
                pick: Pick::Run,
            }
        }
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

pub(super) fn items(proj: &ProjectFormState, scripts: &Scripts, reading: Reading) -> Vec<ProjectItem> {
    let home = proj.browse_home.as_deref();
    match &proj.panel {
        ProjectPanel::Action { action, copy } => review_items(action, copy.as_deref(), scripts, reading, home),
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
    small(color, p).child(text)
}

fn small(color: u32, p: Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(color))
}

fn literal(text: String, p: Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .font(literal_font(p.mono))
        .text_size(p.mono.px(style::SMALL))
        .line_height(p.mono.line(LITERAL_LINE))
        .text_color(rgb(p.text))
        .child(text)
}

fn around_output(p: Palette) -> Pixels {
    p.interface.line(18.) + px(4. + 2. * OUTPUT_INSET)
}

fn printed_height(scroll: &ScrollHandle) -> Pixels {
    scroll.bounds().size.height + scroll.max_offset().y
}

fn output(
    surface: &AgentSurface,
    (id, name): (&'static str, &str),
    shown: &Shown<'_>,
    share: Pixels,
    p: Palette,
    cx: &Context<AgentSurface>,
) -> Option<Div> {
    let text = plain_output(shown.text);
    if text.is_empty() {
        return None;
    }
    let cut = match (shown.truncated, shown.omitted) {
        (false, _) => String::new(),
        (true, 0) => " · Only the start is kept".into(),
        (true, bytes) => format!(" · {} left out", crowbar_ui::file_size(bytes)),
    };
    let label = format!("{name}{cut} · Not saved");
    let line = p.mono.line(LITERAL_LINE);
    let around = around_output(p);
    let scroll = shown.scroll.clone();
    let lines = line * text.lines().count() as f32;
    let needs = move |scroll: &ScrollHandle| lines.max(printed_height(scroll)).min(share - around).max(line);
    let held = needs(&scroll);
    let log_scroll = scroll.clone();
    let view = cx.weak_entity();
    let wrapped = canvas(
        move |_, _, cx| {
            if (needs(&log_scroll) - held).abs() > px(0.5) {
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    );
    let log = literal(text.clone(), p)
        .id(id)
        .role(Role::Log)
        .aria_label(label.clone())
        .aria_value(text)
        .overflow_y_scroll()
        .on_key_down(|event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "enter" {
                cx.stop_propagation();
            }
        })
        .flex_shrink(1.)
        .px(px(8.));
    let end = scroll.clone();
    let to_end = (!at_end(&scroll)).then(|| {
        let says = format!("Jump to the newest {}", name.to_lowercase());
        let button = style::icon_button((id, 0_usize), "chevron-down", says, true, p)
            .bg(rgb(p.elevated()))
            .border_color(rgb(p.line))
            .block_mouse_except_scroll()
            .child(tracked(&surface.frame, format!("{id}-newest"), false));
        div()
            .absolute()
            .bottom(px(OUTPUT_INSET))
            .right(px(14.))
            .child(activate_button(
                style::keep_focus(button),
                move |this, w, cx| {
                    end.set_offset(point(px(0.), -end.max_offset().y));
                    this.focus_composer(w, cx);
                    cx.notify();
                },
                cx,
            ))
    });
    Some(
        div()
            .w_full()
            .min_h(around + held)
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                small(p.muted, p)
                    .text_ellipsis()
                    .child(style::clipped_text(label.clone().into(), label.into(), p)),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .py(px(OUTPUT_INSET))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(style::block_fill(p)))
                    .child(
                        scroll_panel(log, scroll.clone(), line, p, None).on_scroll(move |_, _, cx| {
                            let (offset, max) = (scroll.offset().y, scroll.max_offset().y);
                            if max > px(0.) && offset <= px(0.) && offset >= -max {
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .children(to_end)
                    .child(wrapped.absolute().size_0()),
            ),
    )
}

pub(super) fn summary(
    surface: &AgentSurface,
    proj: &ProjectFormState,
    state: &AgentState,
    tight: bool,
    p: Palette,
    w: &Window,
    cx: &Context<AgentSurface>,
) -> Option<Stateful<Div>> {
    let scripts = &surface.model.read(cx).scripts;
    let room = w.viewport_size().height;
    match &proj.panel {
        ProjectPanel::Action { action, copy } => {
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
            let lines = action.review(copy.as_deref());
            let spoken = format!("{}\n{says}", lines.join("\n"));
            let [project, place, command] = lines;
            Some(
                summary_card("project-action-review", Vec::new(), room, p)
                    .aria_label(spoken)
                    .when(blocked, |card| card.child(note(says.into(), p.text, p)))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .children([project, place].map(|line| literal(line, p)))
                            .child(literal(command, p).debug_selector(|| "action-command".into()))
                            .when(!blocked, |read| read.child(note(says.into(), p.muted, p)))
                            .child(measured(surface, w, cx)),
                    ),
            )
        }
        ProjectPanel::Run(key) => {
            let entry = scripts.run(*key)?;
            let run = &entry.run;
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
            let [out, err] = surface.project_row.output.shown();
            let place = Place {
                sheet: sheet(surface, w, cx),
                diagnostic: entry.diagnostic().map(str::to_owned),
            };
            let height = surface
                .project_row
                .output
                .height(&place, summary_height(room) - px(2. * CARD_INSET));
            let share = (height - px(STREAM_GAP)) / 2.;
            let least = (around_output(p) + p.mono.line(LITERAL_LINE)) * 2. + px(STREAM_GAP);
            let streams = [
                out.and_then(|out| output(surface, ("action-output", "Output"), &out, share, p, cx))
                    .map(|out| out.flex_shrink(1000.)),
                err.and_then(|err| output(surface, ("action-errors", "Error output"), &err, share, p, cx)),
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
                    .children(diagnostic(entry, p).filter(|_| tight))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex_none()
                            .max_h(height)
                            .flex()
                            .flex_col()
                            .gap(px(STREAM_GAP))
                            .children(streams.into_iter().flatten())
                            .children(quiet)
                            .child(fitted(surface, place, height, least, cx)),
                    ),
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

fn diagnostic(entry: &ActionRun, p: Palette) -> Option<Stateful<Div>> {
    let says = entry.diagnostic()?.to_owned();
    Some(
        note(says.clone(), p.text, p)
            .id("action-diagnostic")
            .role(Role::Alert)
            .aria_label(says),
    )
}

pub(super) fn progress(proj: &ProjectFormState, scripts: &Scripts, tight: bool, p: Palette) -> Option<Div> {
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
            .children(
                diagnostic(entry, p)
                    .filter(|_| !tight)
                    .map(|says| says.max_h(p.grow(90.)).overflow_y_scroll()),
            ),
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
    let now = cx.background_executor().now();
    let row = &mut surface.project_row;
    row.gate.press(&sheet, now);
    row.stops = row.opened.is_some_and(|since| rested(since, now));
}

fn fitted(
    surface: &AgentSurface,
    place: Place,
    height: Pixels,
    least: Pixels,
    cx: &Context<AgentSurface>,
) -> Canvas<()> {
    let card = surface.project_review_scroll().clone();
    let view = cx.weak_entity();
    canvas(
        move |_, _, cx| {
            let room = (card.bounds().size.height - px(2. * CARD_INSET)).max(least);
            if card.max_offset().y > px(0.) && room < height {
                let _ = view.update(cx, |this, _| this.project_row.output.fit(place, room));
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

fn measured(surface: &AgentSurface, w: &Window, cx: &Context<AgentSurface>) -> Canvas<()> {
    let sheet = sheet(surface, w, cx);
    let line = w.pixel_snap(sheet.faces[0].line(LITERAL_LINE));
    let view = cx.weak_entity();
    canvas(
        move |bounds, w, cx| {
            let screen = Bounds::new(Point::default(), w.viewport_size());
            let shown = screen.intersect(&w.content_mask().bounds);
            let shown = View {
                top: shown.top() - bounds.top(),
                bottom: shown.bottom() - bounds.top(),
                end: bounds.size.height,
                width: bounds.size.width,
                line,
            };
            let now = cx.background_executor().now();
            let changed = view.update(cx, |this, _| {
                let row = &mut this.project_row;
                let changed = row.gate.laid_out(sheet, shown, now);
                if changed {
                    row.scroll.scroll_to_item(row.index);
                }
                changed
            });
            if changed.is_ok_and(|changed| changed) {
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub(super) fn run_reviewed(surface: &mut AgentSurface, w: &mut Window, cx: &mut Context<AgentSurface>) {
    let ProjectPanel::Action { action, copy } = surface.model.read(cx).agent.project().panel.clone() else {
        return;
    };
    let sheet = sheet(surface, w, cx);
    match surface.project_row.gate.release(&sheet) {
        Reading::Unmeasured | Reading::TooSmall => {}
        Reading::Partial => {
            let scroll = surface.project_review_scroll();
            let next = scroll.offset().y - surface.project_row.gate.ahead();
            scroll.set_offset(point(px(0.), next.clamp(-scroll.max_offset().y, px(0.))));
        }
        Reading::Whole => {
            if let Ok(key) = run_action(&surface.model, &action, copy.as_deref(), cx) {
                surface.action(ThreadAction::ViewRun(key), w, cx);
            }
        }
    }
    cx.notify();
}

pub(super) fn restore_focus(surface: &mut AgentSurface, w: &mut Window, cx: &mut Context<AgentSurface>) {
    if matches!(surface.model.read(cx).agent.project().panel, ProjectPanel::Run(_)) {
        surface.focus_composer(w, cx);
        cx.defer_in(w, |_, _, cx| cx.notify());
    }
}

pub(super) fn check(surface: &AgentSurface, cx: &App) {
    let _ = surface
        .model
        .read(cx)
        .tx
        .send(crate::events::Event::CheckProjectActions);
}

pub(super) fn stop(surface: &mut AgentSurface, key: u64, cx: &mut Context<AgentSurface>) {
    if std::mem::take(&mut surface.project_row.stops) {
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
    let unstopped = active && entry.stop_error.is_some();
    let (glyph, color) = if unstopped {
        ("alert", p.danger())
    } else {
        tone(entry, p)
    };
    let others = if more > 0 {
        format!(" · {more} more")
    } else {
        String::new()
    };
    let label = if unstopped {
        "Could not stop".into()
    } else {
        outcome(entry)
    };
    let spoken = if active && !unstopped {
        entry.state().into()
    } else {
        label.clone()
    };
    let [spoken, label] = [spoken, label].map(|says| format!("{name} · {says}{others}"));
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
