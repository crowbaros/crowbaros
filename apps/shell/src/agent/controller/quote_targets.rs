use super::{AgentController, QuoteChoice, QuoteTarget, display_folder_path};
use crowbar_protocol::lever::ProjectSummary;
use std::collections::HashMap;

impl QuoteTarget {
    pub(super) fn conversation(project: &ProjectSummary, thread: Option<String>) -> Self {
        Self::Conversation {
            project: Box::new(ProjectSummary {
                start: Default::default(),
                ..project.clone()
            }),
            thread,
        }
    }

    pub(super) fn new_in_project(project: &ProjectSummary) -> Self {
        Self::NewInProject(Box::new(ProjectSummary {
            start: Default::default(),
            ..project.clone()
        }))
    }
}

impl AgentController {
    pub(crate) fn quote_target_options(&self) -> Vec<QuoteChoice> {
        let home = self.project().browse_home.as_deref();
        let mut choices = vec![QuoteChoice {
            target: QuoteTarget::NewThread,
            title: "New thread".into(),
            detail: "No project · Home".into(),
            project: None,
        }];
        choices.extend(self.project().saved.iter().map(|project| QuoteChoice {
            target: QuoteTarget::new_in_project(project),
            title: format!("New thread in {}", project.name),
            detail: display_folder_path(&project.primary, home),
            project: Some(project.id.clone()),
        }));
        for project in self.project().saved.iter() {
            let row = project.conversation(self.state().threads());
            if row.is_some_and(|row| row.archived) {
                continue;
            }
            let folder = row.map_or(&project.primary, |row| &row.cwd);
            choices.push(QuoteChoice {
                target: QuoteTarget::conversation(project, row.map(|row| row.thread.clone())),
                title: format!("Project conversation in {}", project.name),
                detail: display_folder_path(folder, home),
                project: Some(project.id.clone()),
            });
        }
        for draft in self.visible_drafts() {
            let detail = match &draft.project {
                Some(project) if self.project().destination(project).is_some() => {
                    format!("{} · {}", project.name, display_folder_path(&project.primary, home))
                }
                Some(_) => continue,
                None => "No project".into(),
            };
            choices.push(QuoteChoice {
                target: QuoteTarget::Draft(draft.id.clone()),
                title: format!("Draft · {}", draft.title()),
                detail,
                project: draft.project.as_ref().map(|p| p.id.clone()),
            });
        }
        for thread in self
            .state()
            .threads()
            .iter()
            .filter(|thread| !thread.archived && thread.parent.as_ref().is_none_or(|link| link.independent))
        {
            let name = match thread.project.as_deref() {
                Some(id) => {
                    let Some(project) = self.project().recoverable(id) else {
                        continue;
                    };
                    &project.name
                }
                None if !thread.project_choices.is_empty() => "Project undecided",
                None => "No project",
            };
            let detail = if thread.cwd.is_empty() {
                name.into()
            } else {
                format!("{name} · {}", display_folder_path(&thread.cwd, home))
            };
            choices.push(QuoteChoice {
                target: QuoteTarget::Thread(thread.thread.clone()),
                title: if thread.title.trim().is_empty() {
                    "Untitled thread".into()
                } else {
                    thread.title.clone()
                },
                detail,
                project: thread.project.clone(),
            });
        }
        let mut counts = HashMap::new();
        for choice in &choices {
            *counts.entry((choice.title.clone(), choice.detail.clone())).or_insert(0) += 1;
        }
        let mut roots = HashMap::new();
        for project in self.project().saved.iter() {
            *roots.entry((&project.name, &project.primary)).or_insert(0) += 1;
        }
        for choice in &mut choices {
            if counts[&(choice.title.clone(), choice.detail.clone())] == 1 {
                continue;
            }
            let label = match &choice.target {
                QuoteTarget::Thread(id) | QuoteTarget::Draft(id) => id.clone(),
                QuoteTarget::Conversation { project, .. } if roots[&(&project.name, &project.primary)] == 1 => {
                    display_folder_path(&project.primary, home)
                }
                QuoteTarget::Conversation { project, .. } | QuoteTarget::NewInProject(project) => project.id.clone(),
                QuoteTarget::NewThread => continue,
            };
            choice.detail = format!("{label} · {}", choice.detail);
        }
        let default = self.default_global_quote_target().0;
        if let Some(index) = choices.iter().position(|choice| choice.target == default) {
            choices[..=index].rotate_right(1);
        }
        choices
    }
}
