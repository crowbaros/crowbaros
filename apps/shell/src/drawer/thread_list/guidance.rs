// SPDX-License-Identifier: MIT

use super::{
    AgentSurface, Controls, RowPlace, ThreadAction, activate_button, display_folder_path, icon, style, tracked,
};
use crate::agent::{GuidanceRead, ShowGuidance};
use crate::theme::{Palette, literal_font};
use crowbar_protocol::lever::{
    DefinitionKind, Guidance, HarnessGuidance, InstructionState, SessionInstructions, SkillState, ThreadCapabilities,
};
use gpui::{prelude::FluentBuilder as _, *};

const TOOLS_AT_FIRST: usize = 6;

#[derive(Debug, PartialEq, Eq)]
struct Part {
    title: &'static str,
    lines: Vec<Line>,
}

#[derive(Debug, PartialEq, Eq)]
enum Line {
    Literal(String, &'static str),
    Said(String),
}

fn instruction_lines(given: &SessionInstructions, lines: &mut Vec<Line>) {
    if let Some(reason) = &given.withheld {
        lines.push(Line::Said(reason.clone()));
    } else if given.sources.is_empty() {
        lines.push(Line::Said("None apply.".into()));
    } else {
        source_lines(given, lines);
    }
}

fn source_lines(given: &SessionInstructions, lines: &mut Vec<Line>) {
    for source in &given.sources {
        let note = match source.state {
            InstructionState::Applies if source.path.kind() == DefinitionKind::Skill => {
                "listed by name and description"
            }
            InstructionState::Applies => "",
            InstructionState::Replaced => "replaced by a more specific file",
            InstructionState::TooLong => "left out, too long together",
            InstructionState::Invalid => "couldn’t read this skill",
        };
        lines.push(Line::Literal(source.path.to_string(), note));
    }
}

fn instructions(guidance: &Guidance) -> Part {
    let next = guidance.harnesses.first().map(|harness| &harness.instructions);
    let includes_skills = |given: &SessionInstructions| {
        given
            .sources
            .iter()
            .any(|source| source.path.kind() == DefinitionKind::Skill)
    };
    let mut lines = Vec::new();
    let title = if let Some(started) = &guidance.started {
        instruction_lines(&started.given, &mut lines);
        if started.given.withheld.is_some() && !started.given.sources.is_empty() {
            lines.push(Line::Said("It still has these from an earlier start.".into()));
            source_lines(&started.given, &mut lines);
        }
        if let Some(revision) = &started.given.revision {
            let short = revision.get(..8).unwrap_or(revision).to_owned();
            lines.push(Line::Literal(short, "saved revision"));
        }
        if started.changed {
            lines.push(Line::Said(
                "Changed since. This thread gets the new version when its harness next starts.".into(),
            ));
        }
        if includes_skills(&started.given) {
            "Instructions and skills at its last start"
        } else {
            "Instructions at its last start"
        }
    } else {
        match next {
            Some(next) => instruction_lines(next, &mut lines),
            None => lines.push(Line::Said("This thread’s harness is no longer set up.".into())),
        }
        if next.is_some_and(includes_skills) {
            "Instructions and skills for its next start"
        } else {
            "Instructions for its next start"
        }
    };
    Part { title, lines }
}

fn repository(harness: &HarnessGuidance, folder: Option<&str>, home: Option<&str>) -> Part {
    let lines = if harness.repository.is_empty() {
        vec![Line::Said("No guidance files found.".into())]
    } else {
        let file = |path: &str| {
            let within = folder.and_then(|folder| path.strip_prefix(folder)?.strip_prefix('/'));
            within.map_or_else(|| display_folder_path(path, home), str::to_owned)
        };
        harness
            .repository
            .iter()
            .map(|found| {
                let note = if found.read_by_harness {
                    "read by the harness itself"
                } else {
                    "found"
                };
                Line::Literal(file(&found.path), note)
            })
            .collect()
    };
    Part {
        title: "Guidance files",
        lines,
    }
}

fn skills(offered: &ThreadCapabilities, all: bool) -> Option<Part> {
    if offered.skills.is_empty() {
        return None;
    }
    let lines = offered
        .skills
        .iter()
        .flat_map(|skill| {
            let note = match skill.state {
                SkillState::Available => "available",
                SkillState::Personal => "available, your own version",
                SkillState::Missing => "unavailable, not in the harness’s skills folder",
            };
            let about = (all && !skill.description.is_empty()).then(|| Line::Said(skill.description.clone()));
            [Line::Literal(skill.name.clone(), note)].into_iter().chain(about)
        })
        .collect();
    Some(Part {
        title: "Skills from CrowbarOS",
        lines,
    })
}

fn tools(offered: &ThreadCapabilities, all: bool) -> Part {
    let count = offered.tools.len();
    let mut lines = Vec::new();
    if count > 0 {
        let shown = if all { count } else { TOOLS_AT_FIRST.min(count) };
        let names = offered.tools[..shown].join(", ");
        lines.push(Line::Said(if shown < count {
            format!("{count} available: {names} and {} more", count - shown)
        } else {
            format!("{count} available: {names}")
        }));
    }
    lines.extend(offered.unavailable.iter().cloned().map(Line::Said));
    Part {
        title: "Tools from Lever",
        lines,
    }
}

fn parts(guidance: &Guidance, folder: Option<&str>, home: Option<&str>, all: bool) -> Vec<Part> {
    let mut parts = vec![instructions(guidance)];
    parts.extend(
        guidance
            .harnesses
            .first()
            .map(|harness| repository(harness, folder, home)),
    );
    if let Some(offered) = &guidance.capabilities {
        parts.extend(skills(offered, all));
        parts.push(tools(offered, all));
    }
    parts
}

fn has_more(guidance: &Guidance) -> bool {
    guidance.capabilities.as_ref().is_some_and(|offered| {
        offered.tools.len() > TOOLS_AT_FIRST || offered.skills.iter().any(|skill| !skill.description.is_empty())
    })
}

fn draw(id: String, part: Part, p: Palette) -> Stateful<Div> {
    let spoken: Vec<_> = part
        .lines
        .iter()
        .map(|line| match line {
            Line::Literal(text, "") | Line::Said(text) => text.trim_end_matches('.').to_owned(),
            Line::Literal(text, note) => format!("{text}, {note}"),
        })
        .collect();
    div()
        .id(SharedString::from(id))
        .role(Role::Label)
        .aria_label(format!("{}: {}", part.title, spoken.join(". ")))
        .w_full()
        .pt(px(4.))
        .flex()
        .flex_col()
        .gap_y(px(4.))
        .child(div().text_color(rgb(p.muted)).child(part.title))
        .children(part.lines.into_iter().map(|line| {
            let row = div().w_full().min_w_0().whitespace_normal().text_color(rgb(p.text));
            match line {
                Line::Said(text) => row.child(text),
                Line::Literal(text, note) => row
                    .flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .font(literal_font(p.mono))
                            .text_size(p.mono.px(style::SMALL))
                            .child(text),
                    )
                    .when(!note.is_empty(), |row| {
                        row.child(div().min_w_0().text_color(rgb(p.muted)).child(note))
                    }),
            }
        }))
}

struct Choice {
    control: String,
    label: &'static str,
    name: &'static str,
    open: Option<bool>,
    action: ThreadAction,
}

impl AgentSurface {
    fn guidance_button(
        &self,
        choice: Choice,
        project: Option<&str>,
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Choice {
            control,
            label,
            name,
            open,
            action,
        } = choice;
        let glyph = if open == Some(true) {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let focus = controls.push(&control, project, false, cx);
        let button = div()
            .id(SharedString::from(control.clone()))
            .role(Role::Button)
            .aria_label(name)
            .when_some(open, gpui::StatefulInteractiveElement::aria_expanded)
            .track_focus(&focus)
            .relative()
            .tab_index(0)
            .py(px(4.))
            .px(px(4.))
            .w_full()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(icon(glyph, p.muted, 12.).flex_none())
            .child(div().min_w_0().flex_1().child(label))
            .child(tracked(&self.frame, control, self.navigation().in_thread_area));
        activate_button(button, move |this, w, cx| this.action(action.clone(), w, cx), cx)
    }

    pub(super) fn thread_guidance(
        &self,
        place: &RowPlace<'_>,
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let agent = &self.model.read(cx).agent;
        let read = agent.guidance(place.id).cloned();
        let home = agent.project().browse_home.clone();
        let show = |show| ThreadAction::Guidance {
            thread: place.id.to_owned(),
            show,
        };
        let toggle = Choice {
            control: format!("thread-guidance:{}", place.id),
            label: "Instructions, skills and tools",
            name: "Instructions, skills and tools for this thread",
            open: Some(read.is_some()),
            action: show(if read.is_some() {
                ShowGuidance::Hidden
            } else {
                ShowGuidance::Summary
            }),
        };
        let mut children = vec![self.guidance_button(toggle, place.project, controls, p, cx)];
        let status = |text: &'static str| {
            div()
                .id(SharedString::from(format!("detail-guidance-{}", place.id)))
                .role(Role::Status)
                .aria_label(text)
                .pl(px(20.))
                .child(text)
        };
        match read {
            None => {}
            Some(GuidanceRead::Loading) => children.push(status("Checking…")),
            Some(GuidanceRead::Unavailable) => {
                children.push(status("Lever could not say. Close this and open it again."));
            }
            Some(GuidanceRead::Ready { guidance, all }) => {
                let threads = place.state.threads();
                let folder = threads
                    .iter()
                    .find(|row| row.thread == place.id)
                    .map(|row| row.cwd.as_str());
                for (index, part) in parts(&guidance, folder, home.as_deref(), all).into_iter().enumerate() {
                    children.push(draw(format!("detail-guidance-{}-{index}", place.id), part, p).pl(px(20.)));
                }
                let more = has_more(&guidance).then(|| Choice {
                    control: format!("thread-guidance-all:{}", place.id),
                    label: if all { "Show less" } else { "Show every skill and tool" },
                    name: if all {
                        "Show fewer skills and tools"
                    } else {
                        "Show every skill and tool"
                    },
                    open: Some(all),
                    action: show(if all {
                        ShowGuidance::Summary
                    } else {
                        ShowGuidance::Everything
                    }),
                });
                let edit = place
                    .project
                    .filter(|project| !project.is_empty())
                    .map(|project| Choice {
                        control: format!("thread-guidance-edit:{}", place.id),
                        label: "Edit this project’s instructions",
                        name: "Edit this project’s instructions in Lever Settings",
                        open: None,
                        action: ThreadAction::OpenSettings {
                            page: Some(crowbar_protocol::lever::project_settings_page(project)),
                        },
                    });
                for choice in more.into_iter().chain(edit) {
                    children.push(self.guidance_button(choice, place.project, controls, p, cx));
                }
            }
        }
        children
    }
}
