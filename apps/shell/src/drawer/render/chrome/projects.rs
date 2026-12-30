// SPDX-License-Identifier: MIT
use super::super::controls::{FolderRowSpec, control_id};
use super::*;
use crate::agent::controller::{CloneStep, GoalsPanel, LinkedView, ProjectFormState, ProjectPanel};
use crate::drawer::{ProjectCursor, review_gate::Reading, run_output::stay_at_end};
use crowbar_protocol::lever::{ProjectSummary, ThreadSummary};
use std::collections::HashMap;

mod actions;
mod archive;
mod clone;
mod goals;
mod linked;
mod moves;
mod new_folder;
mod notes;
mod paired;

use new_folder::FieldNote;

pub(in crate::drawer::render) use actions::action_notice;

const CARD_INSET: f32 = 6.;
const OPEN_TERMINAL: &str = "Open terminal here";

enum Pick {
    Source(&'static str),
    Action(ThreadAction),
    Run,
    Check,
    Stop(u64),
}

pub(in crate::drawer::render) struct ProjectItem {
    glyph: &'static str,
    name: String,
    detail: String,
    folder_key: Option<u64>,
    pick: Pick,
}

fn action(glyph: &'static str, name: &str, detail: &str, action: ThreadAction) -> ProjectItem {
    ProjectItem {
        glyph,
        name: name.into(),
        detail: detail.into(),
        folder_key: None,
        pick: Pick::Action(action),
    }
}

fn summary_height(room: Pixels) -> Pixels {
    (room / 2.).clamp(px(120.), px(420.))
}

/// `room` is the height of the drawer, which the review can fill halfway
/// before it scrolls.
fn summary_card(id: &'static str, lines: Vec<String>, room: Pixels, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(lines.join("\n"))
        .w_full()
        .max_h(summary_height(room))
        .min_h_0()
        .overflow_y_scroll()
        .px(px(14.))
        .py(px(CARD_INSET))
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(lines.into_iter().enumerate().map(|(i, line)| {
            div()
                .w_full()
                .flex_none()
                .text_size(p.interface.px(style::UI))
                .line_height(p.interface.line(19.))
                .text_color(rgb(if i < 2 { p.text } else { p.muted }))
                .child(line)
        }))
}

fn folder_key(project: &ProjectSummary, path: &str) -> u64 {
    let identity = project.folder_identities.get(path).map(|dir| &dir.0);
    gpui::hash(&(&project.id, &project.name, path, identity))
}

impl ProjectItem {
    fn folder_action(&self) -> Option<&str> {
        match self.action()? {
            ThreadAction::OpenProjectFolder { path, .. } | ThreadAction::RecoverFolder(path) => Some(path),
            _ => None,
        }
    }

    fn action(&self) -> Option<&ThreadAction> {
        match &self.pick {
            Pick::Action(action) => Some(action),
            Pick::Source(_) | Pick::Run | Pick::Check | Pick::Stop(_) => None,
        }
    }

    fn matches(&self, target: &ThreadAction) -> bool {
        use ThreadAction::OpenProjectFolder;

        match (self.action(), target) {
            (
                Some(OpenProjectFolder { project, app, path, .. }),
                OpenProjectFolder {
                    project: id,
                    app: what,
                    path: folder,
                    ..
                },
            ) => (project, app, path) == (id, what, folder),
            (Some(ThreadAction::ReviewAction { action, .. }), ThreadAction::ReviewAction { action: other, .. }) => {
                (&action.project, &action.script_id) == (&other.project, &other.script_id)
            }
            (action, _) => action == Some(target),
        }
    }

    pub(in crate::drawer::render) fn press(&self, surface: &mut AgentSurface, w: &Window, cx: &Context<AgentSurface>) {
        actions::press(surface, w, cx);
    }

    fn id(&self) -> String {
        match &self.pick {
            Pick::Source(key) => format!("project-source:{key}"),
            Pick::Run => "run-action".into(),
            Pick::Check => "check-actions".into(),
            Pick::Stop(key) => format!("stop-action:{key}"),
            Pick::Action(ThreadAction::NewInProject(id)) => format!("project-new-thread:{id}"),
            Pick::Action(action) => control_id(action),
        }
    }

    pub(in crate::drawer::render) fn activate(
        &self,
        surface: &mut AgentSurface,
        w: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) {
        let agent = &surface.model.read(cx).agent;
        if let Pick::Stop(key) = self.pick {
            actions::stop(surface, key, cx);
            return;
        }
        if agent.project().saving
            || agent.project().opening_folder
            || agent.state().is_busy()
            || (!agent.state().connected() && !agent.project().picking_destination())
        {
            return;
        }
        match &self.pick {
            Pick::Source(key) => surface.project_pick(key, w, cx),
            Pick::Action(action) => surface.action(action.clone(), w, cx),
            Pick::Run => actions::run_reviewed(surface, w, cx),
            Pick::Check => actions::check(surface, cx),
            Pick::Stop(_) => {}
        }
    }
}

impl ProjectCursor {
    fn show(&mut self, items: &[ProjectItem], index: usize) {
        self.index = index;
        self.action = items.get(index).and_then(ProjectItem::action).cloned().map(Box::new);
        self.scroll.scroll_to_item(index);
    }

    pub(in crate::drawer::render) fn highlighted(&mut self, items: &[ProjectItem], query: &str) -> Option<usize> {
        if items.is_empty() {
            return None;
        }
        if matches!(items[0].action(), Some(ThreadAction::LaunchIn(_)))
            && !self.navigated
            && (items.len() > 1 || query.trim().is_empty())
        {
            return None;
        }
        if !items
            .get(self.index)
            .is_some_and(|item| item.action() == self.action.as_deref())
        {
            let action = self.action.as_deref();
            let found = action.and_then(|target| items.iter().position(|item| item.matches(target)));
            let index = match (found, action) {
                (Some(index), _) => index,
                (None, Some(ThreadAction::ChooseProject(Some(_)) | ThreadAction::LaunchIn(_))) => return None,
                (None, Some(ThreadAction::SetDestination(Some(_)))) => {
                    if !query.trim().is_empty() {
                        return None;
                    }
                    items
                        .iter()
                        .position(|item| item.matches(&ThreadAction::SetDestination(None)))?
                }
                _ => self.index.min(items.len() - 1),
            };
            self.show(items, index);
        }
        Some(self.index)
    }

    pub(in crate::drawer::render) fn step_project(&mut self, items: &[ProjectItem], query: &str, up: bool) {
        self.pointer_moved = false;
        let index = match self.highlighted(items, query) {
            Some(row) => stepped_row(row, items.len(), up),
            None if up => items.len().saturating_sub(1),
            None => 0,
        };
        self.navigated = true;
        self.show(items, index);
    }
}

fn project_items(
    proj: &ProjectFormState,
    state: &agent::AgentState,
    draft: Option<&crowbar_protocol::lever::ProjectCopy>,
    scripts: &crate::model::Scripts,
    reading: Reading,
    query: &str,
) -> Vec<ProjectItem> {
    let threads = state.threads();
    let source = |key, glyph, name: &str, detail: &str| ProjectItem {
        glyph,
        name: name.into(),
        detail: detail.into(),
        folder_key: None,
        pick: Pick::Source(key),
    };
    let entry = |p: &ProjectSummary, action| ProjectItem {
        glyph: crate::catalog::project_icon(&p.icon).name(),
        name: p.name.clone(),
        detail: display_folder_path(&p.primary, proj.browse_home.as_deref()),
        folder_key: Some(folder_key(p, &p.primary)),
        pick: Pick::Action(action),
    };
    match &proj.panel {
        ProjectPanel::Closed
        | ProjectPanel::Paired(_)
        | ProjectPanel::Clone(_)
        | ProjectPanel::Goals(_)
        | ProjectPanel::Notes(_) => Vec::new(),
        ProjectPanel::Destination { .. } | ProjectPanel::Move { .. } | ProjectPanel::Launch { .. } => {
            let destination = |project: Option<&ProjectSummary>| {
                if matches!(proj.panel, ProjectPanel::Launch { .. }) {
                    ThreadAction::LaunchIn(project.cloned().map(Box::new))
                } else {
                    ThreadAction::SetDestination(project.map(|p| p.id.clone()))
                }
            };
            let query = query.trim().to_lowercase();
            let mut items = proj
                .saved
                .iter()
                .filter(|p| {
                    p.name.to_lowercase().contains(&query)
                        || std::iter::once(&p.primary).chain(&p.folders).any(|path| {
                            path.to_lowercase().contains(&query)
                                || display_folder_path(path, proj.browse_home.as_deref())
                                    .to_lowercase()
                                    .contains(&query)
                        })
                })
                .map(|p| entry(p, destination(Some(p))))
                .collect::<Vec<_>>();
            if "no project".contains(&query) || "~".contains(&query) {
                items.push(ProjectItem {
                    glyph: "reply",
                    name: "No project".into(),
                    detail: "Start in your home folder".into(),
                    folder_key: None,
                    pick: Pick::Action(destination(None)),
                });
            }
            items
        }
        ProjectPanel::ReviewMove { .. } | ProjectPanel::Moved(_) | ProjectPanel::Recover { .. } => moves::items(proj),
        ProjectPanel::Action { .. } | ProjectPanel::Run(_) => actions::items(proj, scripts, reading),
        ProjectPanel::ReviewArchive { .. }
        | ProjectPanel::Archived
        | ProjectPanel::ArchivedProject(_)
        | ProjectPanel::ArchivedThread { .. } => archive::items(proj, threads),
        ProjectPanel::Make(_) => project_sources("")
            .into_iter()
            .map(|(key, glyph, name, detail)| source(key, glyph, name, detail))
            .collect(),
        ProjectPanel::Add => {
            let mut items = vec![
                source(
                    "folder",
                    "folder",
                    "Open folder",
                    "Use an existing folder or repository",
                ),
                source(
                    "new",
                    "folder-plus",
                    "Create folder",
                    "Name a new folder and choose where it goes",
                ),
                ProjectItem {
                    glyph: "copy",
                    name: "Clone a Git repository".into(),
                    detail: "Open the clone as a project".into(),
                    folder_key: None,
                    pick: Pick::Action(ThreadAction::CloneProject),
                },
            ];
            items.extend(
                proj.saved
                    .iter()
                    .map(|p| entry(p, ThreadAction::InspectProject(p.id.clone()))),
            );
            if proj.hidden.iter().any(|project| project.archive.is_none()) {
                items.push(ProjectItem {
                    glyph: "refresh",
                    name: "Recover projects".into(),
                    detail: "Restore a removed project or locate a folder".into(),
                    folder_key: None,
                    pick: Pick::Action(ThreadAction::HiddenProjects),
                });
            }
            if proj.hidden.iter().any(|project| project.archive.is_some())
                || threads.iter().any(|thread| thread.archived)
            {
                items.push(action(
                    "folder",
                    "Archived",
                    "Read or restore projects and threads",
                    ThreadAction::Archived,
                ));
            }
            items.push(action(
                "link",
                "Paired threads",
                "Browse all machines or move a thread · Alt+T",
                ThreadAction::PairedThreads,
            ));
            items
        }
        ProjectPanel::Hidden => proj
            .hidden
            .iter()
            .filter(|project| project.archive.is_none())
            .map(|p| entry(p, ThreadAction::InspectProject(p.id.clone())))
            .collect(),
        ProjectPanel::Inspect(id) => {
            use crowbar_protocol::launcher::FolderApp;

            let Some(project) = proj.recoverable(id) else {
                return Vec::new();
            };
            let hidden = proj.get(id).is_none();
            let mut items = if hidden {
                Vec::new()
            } else {
                vec![
                    source(
                        "add-folder",
                        "folder-plus",
                        "Add folder",
                        "Include another existing folder",
                    ),
                    ProjectItem {
                        glyph: "plus",
                        name: format!("New thread in {}", project.name),
                        detail: display_folder_path(&project.primary, proj.browse_home.as_deref()),
                        folder_key: Some(folder_key(project, &project.primary)),
                        pick: Pick::Action(ThreadAction::NewInProject(id.clone())),
                    },
                ]
            };
            if !hidden {
                items.extend(actions::in_project(
                    project,
                    actions::working_copy(state, draft),
                    scripts,
                    proj.browse_home.as_deref(),
                ));
            }
            for (index, path) in std::iter::once(&project.primary).chain(&project.folders).enumerate() {
                let key = folder_key(project, path);
                let apps = [
                    (FolderApp::Files, "folder", "Open in Files"),
                    (FolderApp::Terminal, "terminal", OPEN_TERMINAL),
                ];
                for (app, glyph, name) in apps.into_iter().filter(|_| !hidden) {
                    items.push(ProjectItem {
                        glyph,
                        name: name.into(),
                        detail: display_folder_path(path, proj.browse_home.as_deref()),
                        folder_key: Some(key),
                        pick: Pick::Action(ThreadAction::OpenProjectFolder {
                            project: id.clone(),
                            index,
                            path: path.clone(),
                            app,
                        }),
                    });
                }
                if project.folder_identities.contains_key(path) {
                    items.push(ProjectItem {
                        glyph: "refresh",
                        name: "Recover folder".into(),
                        detail: display_folder_path(path, proj.browse_home.as_deref()),
                        folder_key: Some(key),
                        pick: Pick::Action(ThreadAction::RecoverFolder(path.clone())),
                    });
                }
            }
            items
        }
        ProjectPanel::Choose { choices, .. } => {
            let mut items = choices
                .iter()
                .filter_map(|id| proj.get(id))
                .map(|p| entry(p, ThreadAction::ChooseProject(Some(p.id.clone()))))
                .collect::<Vec<_>>();
            items.push(ProjectItem {
                glyph: "reply",
                name: "No project".into(),
                detail: "Keep this thread outside projects".into(),
                folder_key: None,
                pick: Pick::Action(ThreadAction::ChooseProject(None)),
            });
            items
        }
    }
}

fn short_folder_names<'a>(
    project: &'a ProjectSummary,
    width: f32,
    p: Palette,
    window: &Window,
) -> HashMap<&'a str, &'a str> {
    let mut names = HashMap::new();
    for path in std::iter::once(&project.primary).chain(&project.folders) {
        let leaf = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        names
            .entry(leaf.trim().to_lowercase())
            .and_modify(|name| *name = None)
            .or_insert(Some((path.as_str(), leaf)));
    }
    let measure = |text: &str, font: Font, size: Pixels| {
        let run = TextRun {
            len: text.len(),
            font,
            ..Default::default()
        };
        window
            .text_system()
            .shape_line(text.to_owned().into(), size, &[run], None)
            .width()
            .ceil()
    };
    let action = Font {
        weight: FontWeight::SEMIBOLD,
        ..p.interface.font()
    };
    let insets = 2. * (1. + 6. + 1. + 10.);
    let icons_and_gaps = 18. + 14. + 3. * 12.;
    let room = px(width - insets - icons_and_gaps) - measure(OPEN_TERMINAL, action, p.interface.px(style::BODY));
    names
        .into_values()
        .flatten()
        .filter(|(_, name)| {
            !name.is_empty()
                && name.trim() == *name
                && !name.contains(char::is_control)
                && measure(name, literal_font(p.mono), p.mono.px(style::SMALL)) <= room
        })
        .collect()
}

fn project_label(text: &'static str, p: Palette) -> Div {
    div()
        .text_size(p.interface.px(style::SMALL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p.muted))
        .child(text)
}

fn project_field(
    frame: &std::rc::Rc<std::cell::RefCell<ControlFrame>>,
    input: Entity<crowbar_ui::TextInput>,
    control: &'static str,
    glyph: Option<&'static str>,
    p: Palette,
    window: &Window,
    cx: &App,
) -> Div {
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .relative()
        .w_full()
        .h(p.grow(34.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(style::RADIUS_M))
        .bg(rgb(field_fill(p)))
        .border_1()
        .border_color(rgb(if focused { p.focus } else { p.line }))
        .flex()
        .items_center()
        .gap(px(6.))
        .when_some(glyph, |d, glyph| {
            d.child(div().flex_none().child(icon(glyph, p.muted, 14.)))
        })
        .child(div().flex_1().min_w_0().child(input))
        .child(tracked(frame, control.into(), false))
}

impl AgentSurface {
    pub(in crate::drawer::render) fn project_rows(&self, query: &str, w: &Window, cx: &App) -> Vec<ProjectItem> {
        let m = self.model.read(cx);
        project_items(
            m.agent.project(),
            m.agent.state(),
            m.agent.draft_copy(),
            &m.scripts,
            actions::reading(self, w, cx),
            query,
        )
    }

    pub(in crate::drawer::render) fn project_bar(
        &mut self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let proj = &controller.project;
        let enabled = state.connected() && !state.is_busy() && !proj.saving;
        let thread = state.open_thread_summary();
        let project_id = state.open_thread_project();
        let project_tip = |project: &crowbar_protocol::lever::ProjectSummary, action: &str| {
            let folder = display_folder_path(&project.primary, proj.browse_home.as_deref());
            format!("{}\n{folder}\n{action} (Ctrl+Shift+P)", project.name)
        };
        let mut bar = div()
            .w(px(column))
            .min_h(p.grow(style::CONTROL))
            .line_height(p.interface.line(20.))
            .mx_auto()
            .px(px(8.))
            .when(column < 280., |b| b.px(px(4.)))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.));
        if state.list_view() {
            bar = bar.child(
                div()
                    .id("projects-heading")
                    .role(Role::Heading)
                    .aria_label("Projects")
                    .pl(px(8.))
                    .text_size(p.interface.px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child("Projects"),
            );
        } else if state.thread().is_none() {
            let tip = state.draft_project().map_or_else(
                || "Change destination (Ctrl+Shift+P)".to_owned(),
                |project| project_tip(project, "Change destination"),
            );
            let tip = style::Tip::new(tip, p).live("draft-destination-tip", window, cx);
            let (name, label) = state.draft_project().map_or_else(
                || ("No project".to_string(), "No project, home folder".to_string()),
                |project| {
                    let name = rows::project_name(project, &proj.saved);
                    let label = format!("{name}, {}", project.primary);
                    (name, label)
                },
            );
            bar = bar
                .child(
                    self.button(
                        "draft-destination",
                        "",
                        ThreadAction::FindDestination { new_thread: false },
                        controller.can_change_destination,
                        p,
                        cx,
                    )
                    .min_w_0()
                    .px(px(6.))
                    .gap(px(6.))
                    .aria_label(format!("Change destination, {label}"))
                    .aria_keyshortcuts("Control+Shift+P")
                    .aria_expanded(proj.picking_destination())
                    .child(
                        p.icon(
                            state.draft_project().map_or(crowbar_ui::Icon::Folder, |project| {
                                crate::catalog::project_icon(&project.icon)
                            }),
                            p.text,
                            14.,
                        )
                        .flex_none(),
                    )
                    .child(
                        div()
                            .debug_selector(|| "thread-project-name".into())
                            .min_w_0()
                            .text_size(p.interface.px(style::UI))
                            .truncate()
                            .child(name),
                    )
                    .child(icon("chevron-down", p.muted, 12.).flex_none())
                    .tooltip(move |_, _| tip.clone().into()),
                )
                .children(self.draft_folder_activity(controller, p, window, cx));
        } else if let Some(project) = project_id.and_then(|id| proj.recoverable(id)) {
            let action = ThreadAction::InspectProject(project.id.clone());
            let name = rows::project_name(project, &proj.saved);
            let label = format!("Project {}, {}", project.name, project.primary);
            let tip =
                style::Tip::new(project_tip(project, "Project details"), p).live("thread-project-tip", window, cx);
            bar = bar.child(
                self.button(format!("project:{}", project.id), "", action, enabled, p, cx)
                    .min_w_0()
                    .px(px(6.))
                    .gap(px(6.))
                    .when(column < 280., |b| b.px(px(3.)).gap(px(4.)))
                    .aria_label(label)
                    .aria_description("Project details")
                    .aria_expanded(matches!(&proj.panel, ProjectPanel::Inspect(id) if id == &project.id))
                    .aria_keyshortcuts("Control+Shift+P")
                    .child(
                        p.icon(crate::catalog::project_icon(&project.icon), p.text, 14.)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .debug_selector(|| "thread-project-name".into())
                            .min_w_0()
                            .text_size(p.interface.px(style::UI))
                            .truncate()
                            .child(name),
                    )
                    .child(p.icon(crowbar_ui::Icon::Info, p.muted, 14.).flex_none())
                    .tooltip(move |_, _| tip.clone().into()),
            );
        } else if thread.is_some_and(|t| !t.archived && !t.project_choices.is_empty()) {
            bar = bar.child(
                self.button(
                    "choose-project",
                    "Choose project",
                    ThreadAction::AskChooseProject,
                    enabled,
                    p,
                    cx,
                )
                .aria_keyshortcuts("Control+Shift+P")
                .aria_expanded(matches!(proj.panel, ProjectPanel::Choose { .. }))
                .text_color(rgb(style::accent_ink(p)))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Choose project (Ctrl+Shift+P)", p)).into()),
            );
        } else if thread.is_some() || state.awaiting_thread_summary() {
            let (name, ink) = if project_id.is_some() {
                ("Project unavailable", p.muted)
            } else {
                ("No project", p.text)
            };
            bar = bar.child(
                div()
                    .id("thread-project")
                    .role(Role::Label)
                    .aria_label(name)
                    .min_w_0()
                    .flex()
                    .items_center()
                    .px(px(7.))
                    .gap(px(6.))
                    .text_size(p.interface.px(style::UI))
                    .text_color(rgb(ink))
                    .child(p.icon(crowbar_ui::Icon::Folder, ink, 14.).flex_none())
                    .child(
                        div()
                            .debug_selector(|| "thread-project-name".into())
                            .min_w_0()
                            .text_ellipsis()
                            .child(name),
                    ),
            );
        }
        if let Some(source) = self.model.read(cx).agent.quote_window() {
            let address = source.id.clone();
            let label = format!("Return to {}", source.short_label());
            bar = bar.child(
                style::icon_button("quote-window", "reply", label, true, p)
                    .aria_keyshortcuts("Control+Shift+J")
                    .child(tracked(&self.frame, "quote-window".into(), false))
                    .on_click(cx.listener(move |this, _, w, cx| this.return_to_source(&address, w, cx))),
            );
        }
        let changes = self.change_view_button(controller, column, p, cx);
        let goals = agent::controller::goal_conversation(state, proj).is_some();
        let compact =
            column < 320. || (changes.is_some() && column < 420.) || (goals && column < f32::from(p.grow(480.)));
        let mut tail = bar.child(div().flex_1());
        if goals {
            let action = ThreadAction::Goal(agent::controller::GoalAction::Open);
            let hint = "Project goals (Ctrl+Shift+G)";
            tail = tail.child(
                self.button("project-goals", "", action, enabled, p, cx)
                    .flex_none()
                    .px(px(7.))
                    .gap(px(5.))
                    .aria_label("Project goals")
                    .aria_description("Read and manage goals in this conversation")
                    .aria_keyshortcuts("Control+Shift+G")
                    .aria_expanded(proj.goals().is_some())
                    .when_else(
                        column < f32::from(p.grow(320.)),
                        |button| button.child(icon("clipboard", p.text, 14.)),
                        |button| button.child("Goals"),
                    )
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(hint, p)).into()),
            );
        }
        if let Some(thread) = state.movable_thread() {
            let label = "Move conversation or start fresh from an excerpt";
            tail = tail.child(
                self.button("move-thread", "", ThreadAction::AskMove(None), enabled, p, cx)
                    .flex_none()
                    .px(px(7.))
                    .gap(px(5.))
                    .text_color(rgb(p.muted))
                    .aria_label(label)
                    .aria_keyshortcuts(if thread.project.is_none() {
                        "Control+Shift+M Control+Shift+P"
                    } else {
                        "Control+Shift+M"
                    })
                    .aria_expanded(matches!(
                        proj.panel,
                        ProjectPanel::Move { .. } | ProjectPanel::ReviewMove { .. }
                    ))
                    .child(p.icon(crowbar_ui::Icon::Transfer, p.muted, 14.).flex_none())
                    .when(!compact, |b| b.child("Move thread"))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(format!("{label} (Ctrl+Shift+M)"), p)).into()),
            );
        }
        tail = tail.children(changes);
        if state.thread().is_none() || state.list_view() {
            let compact_add = compact || (column < 420. && !state.list_view() && state.draft_project().is_some());
            tail = tail.child(
                self.button("add-project", "", ThreadAction::AddProject, enabled, p, cx)
                    .flex_none()
                    .gap(px(6.))
                    .px(px(7.))
                    .text_color(rgb(p.muted))
                    .aria_label("Add project")
                    .aria_keyshortcuts("Control+P")
                    .aria_expanded(matches!(proj.panel, ProjectPanel::Add))
                    .child(icon("folder-plus", p.muted, 15.))
                    .when_else(compact_add, Styled::self_stretch, |b| b.child("Add project"))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Add project (Ctrl+P)", p)).into()),
            );
        }
        tail
    }

    fn wait_for_project_pointer(&self, cx: &Context<Self>) -> Canvas<()> {
        let surface = cx.weak_entity();
        let rows = self.project_row.scroll.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let parked = window.mouse_position();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if event.position != parked {
                        let _ = surface.update(cx, |this, cx| {
                            this.project_row.pointer_moved = true;
                            cx.notify();
                        });
                    } else if event.pressed_button.is_none() && rows.bounds().contains(&parked) {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    pub(in crate::drawer::render) fn project_popup(
        &mut self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        surface_focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let proj = &controller.project;
        let home = proj.browse_home.as_deref();
        let step = self.project_step;
        let query = self.project_search.read(cx).text().to_string();
        let busy = state.is_busy() || proj.saving || proj.opening_folder;
        let available = state.connected() && !busy && (!proj.making() || !state.mode_locked());
        let label = |text| project_label(text, p);
        let linked = proj.linked.view.as_deref();
        let paired = proj.paired();
        let thread_work = step == ProjectStep::Goals
            && available
            && state.configured()
            && proj.goals().is_some_and(|goals| {
                (goals.session_jobs || goals.unmatched_helpers > 0)
                    && goals.can_change()
                    && !goals.editing()
                    && agent::controller::goal_conversation(state, proj) == Some((&goals.project, &goals.thread))
            });
        let stop = (paired.is_none() && linked.is_none() && (state.can_stop() || thread_work)).then(|| {
            if step == ProjectStep::Goals {
                self.stop_button(state, Some("Stop thread"), "Stop thread", AgentIntent::StopTurn, p, cx)
            } else {
                self.stop_control(state, true, p, cx)
            }
        });
        let card_width = (column - 2. * style::GUTTER).min(520.);
        let link_notice = matches!(proj.panel, ProjectPanel::ArchivedThread { .. })
            .then(|| self.link_notice(card_width, p, cx))
            .flatten();
        let field = |input, control, glyph| project_field(&self.frame, input, control, glyph, p, window, cx);
        let inspecting = matches!(proj.panel, ProjectPanel::Inspect(_));
        let title = match (step, &proj.panel) {
            (_, ProjectPanel::Paired(view)) => paired::title(view).into(),
            _ if let Some(view) = linked => linked::title(view),
            (ProjectStep::Sources, ProjectPanel::Make(_)) => "Make this thread a project".to_string(),
            (ProjectStep::Sources, ProjectPanel::Choose { .. }) => "Choose project".into(),
            (ProjectStep::Sources, ProjectPanel::Destination { new_thread: true }) => "New thread in…".into(),
            (ProjectStep::Sources, ProjectPanel::Destination { new_thread: false }) => "Change destination".into(),
            (ProjectStep::Sources, ProjectPanel::Launch { .. }) => "Start in background…".into(),
            (ProjectStep::Sources, ProjectPanel::Hidden) => "Recover projects".into(),
            (ProjectStep::Sources, ProjectPanel::Archived) => "Archived".into(),
            (ProjectStep::Sources, ProjectPanel::ArchivedProject(id)) => proj
                .archived(id)
                .map_or_else(|| "Archived project".into(), |p| p.name.clone()),
            (ProjectStep::Sources, ProjectPanel::ArchivedThread { thread, .. }) => {
                state.threads().iter().find(|row| &row.thread == thread).map_or_else(
                    || "Archived thread".into(),
                    |row| rows::row_title_or_untitled(&row.title),
                )
            }
            (ProjectStep::Sources, ProjectPanel::ReviewArchive { .. }) => "Archive project?".into(),
            (ProjectStep::Sources, ProjectPanel::Inspect(id)) => proj
                .recoverable(id)
                .map_or_else(|| "Project".into(), |p| p.name.clone()),
            (ProjectStep::Goals, ProjectPanel::Goals(panel)) => goals::title(panel, proj),
            (ProjectStep::Goals, _) => "Goals".into(),
            (_, ProjectPanel::Notes(kept)) => {
                let name = proj.get(&kept.project).map_or("this project", |p| p.name.as_str());
                notes::title(&proj.note_drafts, name)
            }
            (ProjectStep::Notes, _) => "Notes".into(),
            (ProjectStep::Sources, panel) => actions::title(panel, &self.model.read(cx).scripts)
                .unwrap_or_else(|| moves::title(panel).unwrap_or("Projects").into()),
            (ProjectStep::Name, _) => "New project".into(),
            (ProjectStep::Clone, _) => "Clone a Git repository".into(),
            (ProjectStep::Folder, ProjectPanel::Recover { locate, .. }) => {
                if *locate {
                    "Locate folder".into()
                } else {
                    "Change folder".into()
                }
            }
            (ProjectStep::Folder, ProjectPanel::Inspect(id)) => proj
                .get(id)
                .map_or_else(|| "Add folder".into(), |p| format!("Add folder to {}", p.name)),
            (ProjectStep::Folder, _) if proj.choosing_parent => "Choose parent folder".into(),
            (ProjectStep::Folder, _) => "Open folder".into(),
        };
        let back = paired.is_some_and(|view| !matches!(view.page, agent::controller::PairedPage::Index))
            || linked.is_some()
            || !matches!(step, ProjectStep::Sources | ProjectStep::Notes | ProjectStep::Goals)
            || proj.goals().is_some_and(GoalsPanel::back)
            || proj.note_drafts.form().is_some()
            || (inspecting && proj.from_projects)
            || matches!(
                proj.panel,
                ProjectPanel::Hidden
                    | ProjectPanel::Archived
                    | ProjectPanel::ArchivedProject(_)
                    | ProjectPanel::ArchivedThread { .. }
            )
            || matches!(
                proj.panel,
                ProjectPanel::ReviewMove { .. } | ProjectPanel::Recover { .. } | ProjectPanel::Action { .. }
            );
        let acting = matches!(proj.panel, ProjectPanel::Action { .. } | ProjectPanel::Run(_));
        let short = match proj.panel {
            ProjectPanel::Run(_) => actions::TIGHT_RUN_BELOW,
            _ => actions::TIGHT_BELOW,
        };
        let tight = (acting || paired.is_some() || linked.is_some()) && style::shorter_than(window, short, p);
        if acting {
            let now = cx.background_executor().now();
            self.project_row.opened.get_or_insert(now);
        }
        let mut bar = div()
            .w_full()
            .h(p.grow(44.))
            .when(
                acting || step == ProjectStep::Goals || paired.is_some() || linked.is_some(),
                Styled::flex_none,
            )
            .pl(px(if back { 6. } else { 14. }))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(4.));
        if back {
            bar = bar.child(
                style::icon_button("agent-project-back", "chevron-left", "Back (Esc)", true, p)
                    .child(tracked(&self.frame, "project-back".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| this.project_back(w, cx)))
                    .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.project_back(w, cx);
                    })),
            );
        }
        let machines = (step == ProjectStep::Sources
            && linked.is_none()
            && matches!(&proj.panel, ProjectPanel::Inspect(id) if proj.get(id).is_some()))
        .then(|| {
            let button = style::icon_button("project-machines", "link", "Paired machines", available, p)
                .aria_keyshortcuts("Alt+M")
                .aria_disabled(!available)
                .child(tracked(&self.frame, "project-machines".into(), false));
            button.when(available, |button| {
                activate_button(
                    button,
                    |this, w, cx| {
                        this.dispatch_intent(AgentIntent::Linked(agent::controller::LinkedAction::Machines), w, cx);
                    },
                    cx,
                )
            })
        });
        bar = bar
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(p.interface.px(style::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .text_ellipsis()
                    .child(title.clone()),
            )
            .children(machines)
            .children(stop)
            .child(
                style::icon_button(
                    "agent-project-close",
                    "close",
                    if step == ProjectStep::Goals {
                        "Close goals"
                    } else if paired.is_some() {
                        "Close paired threads"
                    } else {
                        "Close projects"
                    },
                    true,
                    p,
                )
                .child(tracked(&self.frame, "project-close".into(), false))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.action(ThreadAction::CancelMakeProject, w, cx);
                }))
                .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    this.action(ThreadAction::CancelMakeProject, w, cx);
                })),
            );
        let mut card = div()
            .id("agent-project")
            .role(Role::Dialog)
            .track_focus(surface_focus)
            .aria_label(title.clone())
            .max_h_full()
            .w(px(card_width))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, w, cx| {
                if !this.thread_menu_open()
                    && !this.editing_note(cx)
                    && this.goals_panel(cx).is_none_or(|g| g.edit.is_none())
                {
                    this.action(ThreadAction::CancelMakeProject, w, cx);
                }
            }))
            .child(bar);

        let mut source_keys: &[&str] = &["↑↓ move", "Enter pick", "Esc close"];
        match step {
            _ if let Some(view) = paired => {
                card = card.child(paired::body(self, view, p, window, cx));
            }
            _ if let Some(view) = linked => {
                card = card.child(linked::body(self, proj, view, p, window, cx));
            }
            ProjectStep::Sources => {
                let mut multiple_folders = false;
                let room = window.viewport_size().height;
                let mut folder_names = HashMap::new();
                if let ProjectPanel::Run(key) = proj.panel {
                    stay_at_end(self.project_review_scroll());
                    if let Some(entry) = self.model.read(cx).scripts.run(key) {
                        self.project_row.output.follow(key, &entry.run);
                    }
                }
                let scripts = &self.model.read(cx).scripts;
                card = card.children(actions::progress(proj, scripts, tight, p));
                let can_stop = matches!(proj.panel, ProjectPanel::Run(key)
                    if state.connected() && scripts.run(key).is_some_and(crate::model::ActionRun::can_stop));
                let info = moves::summary(proj, room, p)
                    .or_else(|| archive::summary(proj, room, p))
                    .or_else(|| actions::summary(self, proj, state, tight, p, window, cx));
                if let Some(info) = info {
                    let ready = matches!(
                        proj.panel,
                        ProjectPanel::ArchivedThread {
                            transcript: Some(_),
                            ..
                        }
                    );
                    let transcript = archive::transcript(proj).map(|(thread, text)| {
                        markdown_view::answer_blocks_at(
                            &format!("{}{thread}", crate::drawer::selection::ARCHIVED_SCOPE),
                            markdown::answer_part(text, &mut None),
                            p,
                            style::UI,
                            19.,
                            &self.code_view(cx),
                            &self
                                .selection_render_ctx(state, self.project_review_scroll(), p, cx)
                                .in_thread(Some(thread), None),
                        )
                        .flex_none()
                    });
                    card = card.child(
                        info.children(transcript)
                            .track_scroll(self.project_review_scroll())
                            .when(ready, |info| {
                                info.child(tracked(&self.frame, "archived-transcript".into(), false))
                            }),
                    );
                    card = card.children(link_notice);
                }
                if let ProjectPanel::Inspect(id) = &proj.panel {
                    if let Some(project) = proj.recoverable(id) {
                        multiple_folders = !project.folders.is_empty();
                        if multiple_folders {
                            folder_names = short_folder_names(project, card_width, p, window);
                        }
                        let mut folders = div()
                            .id("project-folders")
                            .w_full()
                            .min_h_0()
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .p(px(14.))
                            .flex()
                            .flex_col()
                            .gap(px(6.));
                        for (index, path) in std::iter::once(&project.primary).chain(&project.folders).enumerate() {
                            let kind = if index == 0 {
                                "Primary folder"
                            } else {
                                "Additional folder"
                            };
                            folders = folders.child(label(kind)).child(
                                div()
                                    .id(("project-folder", index))
                                    .role(Role::Label)
                                    .aria_label(format!("{kind}: {path}"))
                                    .w_full()
                                    .flex_none()
                                    .font(literal_font(p.mono))
                                    .text_size(p.mono.px(style::SMALL))
                                    .line_height(p.mono.line(18.))
                                    .child(display_folder_path(path, home)),
                            );
                        }
                        card = card.child(folders);
                    } else {
                        card = card.child(div().p(px(14.)).child("Waiting for the project list…"));
                    }
                }
                if let ProjectPanel::Choose { thread, choices } = &proj.panel
                    && let Some(t) = state.threads().iter().find(|t| t.thread == *thread)
                {
                    let folder = display_folder_path(&t.cwd, home);
                    let question = if choices.iter().any(|id| proj.get(id).is_none()) {
                        format!(
                            "Some projects for {folder} are hidden. To restore one, press Esc, then Ctrl+P and choose Recover projects."
                        )
                    } else {
                        format!("Which project does this thread belong to? Its folder stays at {folder}.")
                    };
                    card = card.child(div().px(px(14.)).py(px(6.)).text_color(rgb(p.muted)).child(question));
                }
                if proj.picking_destination() {
                    card = card.child(div().px(px(12.)).pb(px(6.)).child(field(
                        self.project_search.clone(),
                        "destination-search",
                        Some("search"),
                    )));
                }
                if let ProjectPanel::Launch { message, .. } = &proj.panel {
                    source_keys = &["↑↓ move", "Enter start", "Esc close"];
                    let hint = if message.is_some() {
                        "Only the text after /launch goes to the new thread."
                    } else {
                        "Start an empty thread and stay here."
                    };
                    card = card.child(div().px(px(14.)).py(px(4.)).text_color(rgb(p.muted)).child(hint));
                }
                let items = self.project_rows(&query, window, cx);
                let on = self.project_row.highlighted(&items, &query);
                if (proj.picking_destination() || matches!(proj.panel, ProjectPanel::Choose { .. })) && on.is_none() {
                    let notice = if items.is_empty() {
                        source_keys = &["Esc close"];
                        "No matching project. Try a name or folder path."
                    } else if matches!(proj.panel, ProjectPanel::Launch { .. })
                        && !self.project_row.navigated
                        && (items.len() > 1 || query.trim().is_empty())
                    {
                        source_keys = &["↑↓ move", "Esc close"];
                        "Choose a destination or narrow the search."
                    } else {
                        source_keys = &["↑↓ move", "Esc close"];
                        "The selected project is no longer listed. Choose another."
                    };
                    card = card.child(
                        div()
                            .id("destination-status")
                            .role(Role::Status)
                            .aria_label(notice)
                            .px(px(14.))
                            .py(px(8.))
                            .text_color(rgb(p.muted))
                            .child(notice),
                    );
                }
                let pointer_moved = self.project_row.pointer_moved;
                let enabled = !busy
                    && (state.connected()
                        || proj.picking_destination() && !matches!(proj.panel, ProjectPanel::Launch { .. }));
                let mut rows = div()
                    .id("project-options")
                    .role(Role::List)
                    .tab_index(0)
                    .aria_label(title.clone())
                    .w_full()
                    .min_h_0()
                    .max_h(px(520.))
                    .when(acting && !items.is_empty(), |rows| {
                        let one = px(32.) + p.interface.line(20.) + p.interface.line(18.);
                        rows.flex_shrink(1000.).min_h(one)
                    })
                    .overflow_y_scroll()
                    .track_scroll(&self.project_row.scroll)
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(2.));
                for (at, item) in items.into_iter().enumerate() {
                    let id = item.id();
                    let enabled = if matches!(item.pick, Pick::Stop(_)) {
                        can_stop
                    } else {
                        enabled
                    };
                    let key = gpui::hash(&(&id, item.folder_key, enabled));
                    let title = format!("{}, {}", item.name, item.detail);
                    let selected = Some(at) == on;
                    let direct = matches!(
                        item.pick,
                        Pick::Action(
                            ThreadAction::ChooseProject(_)
                                | ThreadAction::LaunchIn(_)
                                | ThreadAction::SetDestination(_)
                                | ThreadAction::NewInProject(_)
                                | ThreadAction::OpenProjectFolder { .. }
                        ) | Pick::Run
                            | Pick::Check
                            | Pick::Stop(_)
                    );
                    let open_saved = matches!(item.pick, Pick::Action(ThreadAction::InspectProject(_)));
                    let start_folder = multiple_folders
                        && matches!(
                            item.action(),
                            Some(ThreadAction::OpenProjectFolder {
                                app: crowbar_protocol::launcher::FolderApp::Files,
                                ..
                            })
                        );
                    let target = item.folder_action().filter(|_| multiple_folders);
                    let short_name = target.and_then(|path| folder_names.get(path).copied());
                    let show_detail = !inspecting || (target.is_some() && short_name.is_none());
                    let name = div()
                        .w_full()
                        .text_size(p.interface.px(style::BODY))
                        .line_height(p.interface.line(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .text_ellipsis();
                    let name = if inspecting {
                        name.child(item.name.clone())
                    } else {
                        name.child(style::clipped_text(item.name.clone().into(), title.clone().into(), p))
                    };
                    rows = rows.child(
                        div()
                            .id(("project-option", key))
                            .role(Role::Button)
                            .aria_label(title.clone())
                            .aria_disabled(!enabled)
                            .when(selected, StatefulInteractiveElement::aria_active_descendant)
                            .relative()
                            .w_full()
                            .flex_none()
                            .when((at == 3 && open_saved) || start_folder, |r| r.mt(px(10.)))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(style::RADIUS_M))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .border_1()
                            .border_color(transparent_black())
                            .when(selected, |r| {
                                r.bg(rgb(style::popover_row_focus(p)))
                                    .border_dashed()
                                    .border_color(rgb(p.focus))
                            })
                            .when(!enabled, |r| r.opacity(0.5))
                            .when(enabled && pointer_moved, |r| {
                                r.hover(move |s| s.bg(rgb(style::popover_row_focus(p))))
                            })
                            .child(div().flex_none().child(icon(item.glyph, p.text, 18.)))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(name).when(
                                show_detail,
                                |row| {
                                    row.child(
                                        div()
                                            .w_full()
                                            .text_size(p.interface.px(style::SMALL))
                                            .line_height(p.interface.line(18.))
                                            .when(target.is_some(), |line| {
                                                line.font(literal_font(p.mono))
                                                    .text_size(p.mono.px(style::SMALL))
                                                    .line_height(p.mono.line(18.))
                                            })
                                            .text_color(rgb(p.muted))
                                            .map(|line| {
                                                let detail = item.detail.clone();
                                                if acting {
                                                    let whole = detail.clone().into();
                                                    line.text_ellipsis().child(style::clipped_text(
                                                        detail.into(),
                                                        whole,
                                                        p,
                                                    ))
                                                } else {
                                                    line.child(detail)
                                                }
                                            }),
                                    )
                                },
                            ))
                            .when_some(short_name, |r, name| {
                                r.child(
                                    div()
                                        .debug_selector(|| format!("folder-target:{id}:{name}"))
                                        .flex_none()
                                        .when(direct, |d| d.mr(px(26.)))
                                        .font(literal_font(p.mono))
                                        .text_size(p.mono.px(style::SMALL))
                                        .line_height(p.mono.line(18.))
                                        .text_color(rgb(p.muted))
                                        .child(name.to_owned()),
                                )
                            })
                            .when(!direct, |r| {
                                r.child(div().flex_none().child(icon("chevron-right", p.muted, 14.)))
                            })
                            .child(self.visible_control(id))
                            .when(inspecting, |row| {
                                row.tooltip(move |_, cx| cx.new(|_| style::Tip::new(title.clone(), p)).into())
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    w.prevent_default();
                                    actions::press(this, w, cx);
                                }),
                            )
                            .when(enabled, |r| {
                                r.cursor_pointer()
                                    .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                                        if !matches!(event, ClickEvent::Mouse(_)) {
                                            actions::press(this, w, cx);
                                        }
                                        item.activate(this, w, cx);
                                    }))
                            }),
                    );
                }
                card = card
                    .child(rows)
                    .when(!pointer_moved, |card| card.child(self.wait_for_project_pointer(cx)));
            }
            ProjectStep::Goals => {
                if let Some(panel) = proj.goals() {
                    card = card.children(goals::panel(self, controller, panel, p, window, cx));
                }
            }
            ProjectStep::Notes => {
                if let ProjectPanel::Notes(kept) = &proj.panel {
                    card = card.children(notes::panel(self, controller, kept, p, window, cx));
                }
            }
            ProjectStep::Clone => {
                if let ProjectPanel::Clone(stage) = &proj.panel {
                    let (body, actions) = self.clone_panel(controller, stage, p, window, cx);
                    card = card.child(body).child(actions);
                }
            }
            ProjectStep::Name => {
                let checked = validate_project_form(&proj.name, &proj.folder, proj.place.as_deref());
                let can_confirm = available && !proj.browse_loading && checked.is_ok();
                let says = checked.as_ref().err().map(String::as_str);
                let failed = controller.project_panel_error();
                let destination =
                    new_folder::destination_note(&self.frame, proj, says, "Create folder at", p).beside(failed);
                let name = self.field_group(
                    &self.project_name_input,
                    ("Name", "project-name"),
                    FieldNote::elsewhere(failed),
                    p,
                    window,
                    cx,
                );
                let parent = self.parent_group(available, destination, proj, p, window, cx);
                let body = div()
                    .id("new-folder-body")
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(12.))
                    .child(name)
                    .child(parent);
                card = card.child(self.scrolling_form(body, p)).child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .pt(px(8.))
                        .pb(px(12.))
                        .flex()
                        .child(self.primary_button(
                            "confirm-make-project-btn",
                            if busy {
                                "Saving…"
                            } else if proj.making() {
                                "Make project"
                            } else {
                                "Create folder"
                            },
                            ThreadAction::ConfirmMakeProject,
                            can_confirm,
                            p,
                            cx,
                        )),
                );
            }
            ProjectStep::Folder => {
                card = card.child(div().w_full().px(px(12.)).pt(px(12.)).child(field(
                    self.project_search.clone(),
                    "project-search",
                    Some("search"),
                )));
                if let Some(dir) = proj.browse_dir.clone() {
                    let listed = folder_rows(proj, &query);
                    let on = self.project_row.index.min(listed.len().saturating_sub(1));
                    let mut rows = div()
                        .id("agent-project-folders")
                        .w_full()
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .track_scroll(&self.project_row.scroll)
                        .px(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(2.));
                    for (at, (name, up, path)) in listed.iter().enumerate() {
                        rows = rows.child(self.folder_row(
                            FolderRowSpec {
                                id: SharedString::from(format!("project-dir-{at}:{path}")),
                                name: name.clone(),
                                note: up.then_some("up one folder"),
                                action: ThreadAction::BrowseProjectDir(path.clone()),
                                on: at == on,
                            },
                            p,
                            cx,
                        ));
                    }
                    if listed.is_empty() {
                        rows = rows.child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(if query.is_empty() {
                                    "No folders in here."
                                } else {
                                    "No folder here has that in its name."
                                }),
                        );
                    }
                    let can_use = available && proj.can_use_folder() && query.is_empty();
                    let button = if proj.browse_loading {
                        "Reading folders…"
                    } else if dir == "/" || (Some(dir.as_str()) == home && !proj.choosing_parent) {
                        "Choose a subfolder"
                    } else if busy {
                        "Saving…"
                    } else if proj.choosing_parent {
                        "Use this folder"
                    } else if matches!(proj.panel, ProjectPanel::Recover { .. }) {
                        "Review folder"
                    } else if inspecting {
                        "Add this folder"
                    } else if proj.making() {
                        "Use this folder"
                    } else {
                        "Open this folder"
                    };
                    let identity = proj.browse_identity.as_ref().map(|dir| &dir.0);
                    let use_key = gpui::hash(&(&dir, identity, button, can_use));
                    card = card
                        .child(
                            div()
                                .px(px(14.))
                                .pt(px(10.))
                                .pb(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(label("Folders in"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font(literal_font(p.mono))
                                        .text_size(p.mono.px(style::SMALL))
                                        .text_color(rgb(p.text))
                                        .id("project-current-folder")
                                        .role(Role::Label)
                                        .aria_label(format!("Folders in {dir}"))
                                        .max_h(px(72.))
                                        .overflow_y_scroll()
                                        .line_height(p.mono.line(18.))
                                        .child(display_folder_path(&dir, home)),
                                ),
                        )
                        .child(rows)
                        .child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .py(px(10.))
                                .mt(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .id(("project-use-folder", use_key))
                                        .role(Role::Button)
                                        .aria_label(format!("{button}: {dir}"))
                                        .aria_keyshortcuts("Control+Enter")
                                        .aria_disabled(!can_use)
                                        .relative()
                                        .flex_none()
                                        .when(can_use, |button| button.tab_index(0))
                                        .h(p.grow(style::CONTROL))
                                        .px(px(12.))
                                        .rounded(px(style::RADIUS_S))
                                        .bg(rgb(p.accent))
                                        .border_2()
                                        .border_color(rgb(p.accent))
                                        .flex()
                                        .items_center()
                                        .text_size(p.interface.px(style::UI))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.on_accent))
                                        .focus(move |s| s.border_dashed().border_color(rgb(style::primary_focus(p))))
                                        .when(can_use, |b| b.cursor_pointer().hover(Styled::underline))
                                        .when(!can_use, |b| b.opacity(0.5))
                                        .child(button)
                                        .child(tracked(&self.frame, "project-use-folder".into(), false))
                                        .on_click({
                                            let dir = dir.clone();
                                            cx.listener(move |this, _, w, cx| {
                                                if can_use {
                                                    this.project_use_folder(dir.clone(), w, cx);
                                                }
                                            })
                                        })
                                        .on_action({
                                            let dir = dir.clone();
                                            cx.listener(move |this, _: &SendMessage, w, cx| {
                                                cx.stop_propagation();
                                                if can_use {
                                                    this.project_use_folder(dir.clone(), w, cx);
                                                }
                                            })
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font(literal_font(p.mono))
                                        .text_size(p.mono.px(style::SMALL))
                                        .text_color(rgb(p.muted))
                                        .line_height(p.mono.line(18.))
                                        .relative()
                                        .text_ellipsis()
                                        .child(style::middle_ellipsis(
                                            dir.trim_end_matches('/')
                                                .rsplit('/')
                                                .next()
                                                .filter(|part| !part.is_empty())
                                                .unwrap_or("/"),
                                            36,
                                        ))
                                        .child(tracked(&self.frame, "project-use-folder-name".into(), false)),
                                ),
                        );
                } else if proj.browse_failed
                    && !proj.browse_loading
                    && let Some((name, _, path)) = folder_rows(proj, &query).into_iter().next()
                {
                    card = card.child(div().w_full().px(px(6.)).py(px(6.)).child(self.folder_row(
                        FolderRowSpec {
                            id: SharedString::from(format!("retry-project-folder:{path}")),
                            name,
                            note: None,
                            action: ThreadAction::BrowseProjectDir(path),
                            on: true,
                        },
                        p,
                        cx,
                    )));
                } else {
                    card = card.child(
                        div()
                            .px(px(14.))
                            .py(px(12.))
                            .text_size(p.interface.px(style::UI))
                            .text_color(rgb(p.muted))
                            .child(if proj.browse_loading {
                                "Reading folders…".to_string()
                            } else if busy {
                                format!("Making {} a project…", display_folder_path(&proj.folder, home))
                            } else {
                                display_folder_path(&proj.folder, home)
                            }),
                    );
                }
            }
        }
        if step != ProjectStep::Clone
            && linked.is_none()
            && let Some(err) = controller.project_panel_error()
        {
            let err = err.to_owned();
            card = card.child(
                div()
                    .id("project-error")
                    .role(Role::Alert)
                    .aria_label(err.clone())
                    .w_full()
                    .relative()
                    .max_h(p.interface.line(108.))
                    .overflow_y_scroll()
                    .when(step == ProjectStep::Notes, gpui::Styled::flex_none)
                    .px(px(12.))
                    .pb(px(12.))
                    .child(failure_card(err, p))
                    .child(tracked(&self.frame, "project-error".into(), false)),
            );
        }
        let shortcuts: &[&str] = match step {
            _ if linked.and_then(LinkedView::composer).is_some_and(|peer| {
                peer.start().is_some()
                    && peer
                        .draft(&proj.linked.drafts)
                        .is_none_or(|draft| draft.submitted.is_none())
            }) =>
            {
                &["Tab next", "Ctrl+Enter send", "Esc back"]
            }
            _ if paired.is_some() || linked.is_some() => &["Tab next", "Enter choose", "Esc back"],
            ProjectStep::Sources
                if matches!(
                    proj.panel,
                    ProjectPanel::ReviewMove { .. } | ProjectPanel::Recover { .. } | ProjectPanel::Action { .. }
                ) =>
            {
                &["↑↓ move", "Enter pick", "PgUp/Dn review", "Esc back"]
            }
            ProjectStep::Sources if matches!(proj.panel, ProjectPanel::ReviewArchive { .. }) => {
                &["↑↓ move", "Enter pick", "PgUp/Dn review", "Esc cancel"]
            }
            ProjectStep::Sources if matches!(proj.panel, ProjectPanel::Run(_)) => {
                &["↑↓ move", "Enter pick", "PgUp/Dn output", "Esc close"]
            }
            ProjectStep::Sources if matches!(proj.panel, ProjectPanel::ArchivedThread { .. }) => {
                &["PgUp/Dn read", "Enter restore", "Esc back"]
            }
            ProjectStep::Sources if back => &["↑↓ move", "Enter pick", "Esc back"],
            ProjectStep::Sources => source_keys,
            ProjectStep::Clone => match &proj.panel {
                ProjectPanel::Clone(CloneStep::Edit(_)) => &["Tab next", "Enter review", "Esc back"],
                ProjectPanel::Clone(CloneStep::Review(_)) if proj.clone_available(state) => {
                    &["Ctrl+Enter clone", "Esc edit"]
                }
                ProjectPanel::Clone(CloneStep::Review(_)) => &["Esc edit"],
                ProjectPanel::Clone(CloneStep::Running(_)) => &["Esc cancel"],
                ProjectPanel::Clone(CloneStep::Cloned(_)) if proj.clone_available(state) => &["Enter open", "Esc back"],
                _ => &["Esc back"],
            },
            ProjectStep::Goals => proj.goals().map_or(&["Esc close"][..], goals::shortcuts),
            ProjectStep::Notes => proj
                .notes()
                .map_or(&["Esc close"], |kept| notes::shortcuts(kept, &proj.note_drafts)),
            ProjectStep::Name => &["Tab next", "Enter confirm", "Esc back"],
            ProjectStep::Folder => &["↑↓ move", "Enter open", "Ctrl+Enter use", "Esc back"],
        };
        let shortcuts = (!tight).then(|| {
            let resume = proj.goals().is_some_and(|goals| {
                goals.ready && goals.edit.is_none() && goals.history.is_none() && !goals.retry && !goals.saving()
            }) && proj.has_goal_drafts();
            let shortcuts = resume
                .then_some("D resume draft")
                .into_iter()
                .chain(shortcuts.iter().copied())
                .collect::<Vec<_>>();
            div()
                .id("project-shortcuts")
                .role(Role::Label)
                .aria_label(shortcuts.join(" · "))
                .w_full()
                .px(px(14.))
                .py(px(8.))
                .flex()
                .flex_wrap()
                .gap_x(px(10.))
                .font(literal_font(p.mono))
                .text_size(p.mono.px(style::META))
                .text_color(rgb(p.muted))
                .children(shortcuts.iter().map(|label| div().flex_none().child(*label)))
        });
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(rgb(p.canvas))
            .flex()
            .justify_center()
            .items_start()
            .pt(if tight {
                px(style::GUTTER)
            } else {
                p.grow(AGENT_HEADER_HEIGHT)
            })
            .pb(px(style::GUTTER))
            .child(card.children(shortcuts))
    }
}
