use super::{
    AgentCommand, AgentEffect, AgentState, MoveToProject, ProjectFormState, ProjectPanel, RecoverProjectFolder,
};
use crate::agent::controller::types::{DraftRecovery, NewStagedQuote, QuoteTarget};
use crowbar_protocol::lever::{FolderRecovery, ThreadLocation};

impl ProjectFormState {
    fn location(&self, project: Option<&str>, cwd: Option<&str>) -> Option<ThreadLocation> {
        let (primary, folder_identity) = match project {
            Some(id) => {
                let p = if cwd.is_some() {
                    self.recoverable(id)?
                } else {
                    self.get(id)?
                };
                (p.primary.as_str(), Some(p.folder_identity(cwd.unwrap_or(&p.primary))?))
            }
            None => (self.browse_home.as_deref()?, None),
        };
        Some(ThreadLocation {
            project: project.map(str::to_owned),
            cwd: cwd.unwrap_or(primary).to_owned(),
            folder_identity,
        })
    }

    fn move_request(&self, state: &AgentState, id: &str, to: Option<&str>) -> Option<MoveToProject> {
        let thread = state.movable_thread().filter(|thread| thread.thread == id)?;
        if !state.connected() || state.is_busy() || state.sending() {
            return None;
        }
        Some(MoveToProject {
            thread: id.to_string(),
            turns: thread.turns,
            from: self.location(thread.project.as_deref(), Some(&thread.cwd))?,
            to: self.location(to, None)?,
        })
    }

    pub(in super::super) fn review_move(
        &mut self,
        state: &AgentState,
        destination: Option<&str>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let ProjectPanel::Move { thread, excerpt } = &self.panel else {
            return;
        };
        let Some(request) = self.move_request(state, thread, destination) else {
            self.error = Some("The thread or folder changed. Check the project list again.".into());
            return;
        };
        self.open(
            ProjectPanel::ReviewMove {
                request: Box::new(request),
                excerpt: excerpt.clone(),
            },
            effects,
        );
    }

    fn reviewed_move(&mut self, state: &AgentState) -> Option<&MoveToProject> {
        let ProjectPanel::ReviewMove { request, .. } = &self.panel else {
            return None;
        };
        if self.saving || self.browse_loading {
            return None;
        }
        if !self
            .move_request(state, &request.thread, request.to.project.as_deref())
            .is_some_and(|current| {
                current.turns == request.turns
                    && current.from.same_place(&request.from)
                    && current.to.same_place(&request.to)
            })
        {
            self.error = Some("The thread or folder changed. Review the destination again.".into());
            return None;
        }
        Some(request)
    }

    pub(in super::super) fn move_excerpt(&mut self, text: String) {
        if let ProjectPanel::ReviewMove { excerpt, .. } = &mut self.panel
            && !self.saving
        {
            if text.trim().is_empty() {
                self.error = Some("Copy an excerpt as text, then paste it here.".into());
            } else {
                *excerpt = Some(text.into());
                self.error = None;
            }
        }
    }

    pub(in super::super) fn confirm_move(&mut self, state: &AgentState, undo: bool, effects: &mut Vec<AgentEffect>) {
        if self.saving || self.browse_loading || !state.connected() {
            return;
        }
        let request = if undo {
            let ProjectPanel::Moved(saved) = &self.panel else {
                return;
            };
            let mut request = saved.clone();
            std::mem::swap(&mut request.from, &mut request.to);
            request
        } else {
            let Some(request) = self.reviewed_move(state) else {
                return;
            };
            Box::new(request.clone())
        };
        if request.to.project.as_deref().is_some_and(|id| self.get(id).is_none()) {
            self.error = Some("Restore the project before moving this conversation back.".into());
            return;
        }
        if request.from.same_place(&request.to) {
            self.error = Some("This conversation is already here. Choose a different destination.".into());
            return;
        }
        if !state
            .threads()
            .iter()
            .any(|t| t.thread == request.thread && !t.working && !t.waiting && !t.archived)
            || state.thread() != Some(&request.thread)
            || state.can_stop()
            || !state.thread_options_available()
            || state.in_side()
        {
            self.error = Some("Finish the conversation’s current work and requests before moving it.".into());
            return;
        }
        self.error = None;
        self.saving = true;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::MoveToProject(request)));
    }

    pub(in super::super) fn can_recover_folder(&self, state: &AgentState) -> bool {
        state
            .threads()
            .iter()
            .find(|row| state.thread() == Some(&row.thread))
            .and_then(|row| self.recoverable(row.project.as_deref()?))
            .is_some_and(|project| !project.folder_identities.is_empty())
    }

    fn recovery(&self, id: &str, path: &str) -> Option<RecoverProjectFolder> {
        let identity = self.recoverable(id)?.folder_identities.get(path)?;
        let shared = self
            .saved
            .iter()
            .chain(self.hidden.iter())
            .filter(|p| {
                p.id != id
                    && p.folder_identities
                        .get(path)
                        .is_some_and(|other| other.same_folder(identity))
            })
            .map(|p| p.id.clone())
            .collect();
        Some(RecoverProjectFolder {
            project: id.to_owned(),
            shared,
            path: path.to_owned(),
            identity: identity.clone(),
            action: FolderRecovery::TryAgain,
        })
    }

    pub(in super::super) fn draft_recovery(&self, state: &AgentState) -> Option<DraftRecovery> {
        if self.is_open() || self.pending_folder_check().is_some() {
            return None;
        }
        let project = state.draft_project()?;
        if self.archived(&project.id).is_some() {
            return None;
        }
        if self
            .hidden
            .iter()
            .any(|p| super::same_destination(Some(p), Some(project)))
        {
            return self
                .recovery(&project.id, &project.primary)
                .map(|r| DraftRecovery::Folder(Box::new(r)));
        }
        if self.destination(project).is_none() {
            return Some(DraftRecovery::ChooseDestination(project.id.clone()));
        }
        if !state.showing_project_error() {
            return None;
        }
        let request = self.recovery(&project.id, &project.primary)?;
        Some(DraftRecovery::Folder(Box::new(request)))
    }

    pub(in super::super) fn recover_folder(&mut self, path: &str, effects: &mut Vec<AgentEffect>) {
        let (request, from_draft) = match &self.panel {
            ProjectPanel::Inspect(id) => {
                let Some(request) = self.recovery(id, path) else {
                    self.error = Some("The project folder changed. Open the project again.".into());
                    return;
                };
                (Box::new(request), false)
            }
            ProjectPanel::Recover {
                request, from_draft, ..
            } if request.path == path => {
                let mut request = request.clone();
                request.action = FolderRecovery::TryAgain;
                (request, *from_draft)
            }
            _ => return,
        };
        self.open(
            ProjectPanel::Recover {
                request,
                locate: false,
                from_draft,
            },
            effects,
        );
    }

    pub(in super::super) fn browse_recovery(&mut self, locate: bool, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Recover { locate: choice, .. } = &mut self.panel else {
            return;
        };
        if self.saving || self.browse_open {
            return;
        }
        *choice = locate;
        self.start_browsing(effects);
        effects.push(AgentEffect::ProjectFormOpened);
        effects.push(AgentEffect::Focus(super::FocusTarget::ProjectFolder));
    }

    pub(in super::super) fn review_folder(&mut self, path: String, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Recover {
            request,
            locate,
            from_draft,
        } = &self.panel
        else {
            return;
        };
        let Some(identity) = self.browse_identity.clone() else {
            self.error = Some("Choose a folder Lever can verify.".into());
            return;
        };
        let mut request = request.clone();
        request.action = if *locate {
            if !identity.same_folder(&request.identity) {
                self.error =
                    Some("This is a different folder. Locate the original or go back and choose Change folder.".into());
                return;
            }
            FolderRecovery::Locate { path }
        } else {
            FolderRecovery::Change { path, identity }
        };
        self.open(
            ProjectPanel::Recover {
                request,
                locate: *locate,
                from_draft: *from_draft,
            },
            effects,
        );
    }

    pub(in super::super) fn confirm_recovery(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Recover {
            request, from_draft, ..
        } = &self.panel
        else {
            return;
        };
        if !state.connected() || self.browse_open || self.browse_loading || self.saving {
            return;
        }
        let changed = *from_draft
            && !state
                .draft_project()
                .and_then(|project| {
                    self.recoverable(&project.id)
                        .filter(|p| super::same_destination(Some(p), Some(project)))
                })
                .is_some_and(|project| project.id == request.project && project.primary == request.path);
        if changed
            || !self
                .recovery(&request.project, &request.path)
                .is_some_and(|saved| saved.identity.same_folder(&request.identity) && saved.shared == request.shared)
        {
            self.error = Some("The project or its folders changed. Check them again.".into());
            return;
        }
        self.error = None;
        self.saving = true;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::RecoverProjectFolder(
            request.clone(),
        )));
    }

    pub(in super::super) fn fresh_quote(&mut self, state: &AgentState) -> Option<NewStagedQuote> {
        let destination = self.reviewed_move(state)?.to.project.clone();
        let ProjectPanel::ReviewMove {
            excerpt: Some(excerpt), ..
        } = &self.panel
        else {
            self.error = Some("Select or paste an excerpt to start a fresh thread.".into());
            return None;
        };
        let target = match destination {
            None => QuoteTarget::NewThread,
            Some(id) => QuoteTarget::NewInProject(Box::new(self.get(&id)?.clone())),
        };
        Some(NewStagedQuote {
            target,
            preview: excerpt.to_string(),
            markdown: excerpt.to_string(),
            is_code: false,
            code_language: None,
            comment: String::new(),
            source: None,
            images: Vec::new(),
            set_sticky: false,
        })
    }
}
