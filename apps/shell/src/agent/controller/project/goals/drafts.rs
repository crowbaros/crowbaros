use super::{
    AgentState, ChangeGoal, GOAL_VERSION, GoalChange, GoalEdit, GoalSource, GoalTarget, GoalsEvent, GoalsPanel,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    project: String,
    thread: String,
    edit: Option<GoalEdit>,
    paired: Option<Box<super::PairedForm>>,
    pending: Option<Box<ChangeGoal>>,
    resume: bool,
    error: Option<String>,
}

impl Draft {
    fn belongs_to(&self, panel: &GoalsPanel) -> bool {
        self.project == panel.project && self.thread == panel.thread
    }

    fn waiting_for(&self, key: &str) -> bool {
        self.pending.as_ref().is_some_and(|request| request.key == key)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GoalDrafts(Arc<Vec<Draft>>);

impl GoalDrafts {
    pub(in super::super) fn put_away(&mut self, panel: &mut GoalsPanel, resume: bool) {
        let edit = panel.edit.take();
        let paired = panel
            .paired
            .take()
            .filter(|f| !f.brief.trim().is_empty() || f.paste_error.is_some());
        let pending = panel.pending.take();
        if pending.is_none()
            && paired.is_none()
            && edit
                .as_ref()
                .is_none_or(|edit| !edit.changed && !edit.needs_paste_correction())
        {
            return;
        }
        Arc::make_mut(&mut self.0).push(Draft {
            project: panel.project.clone(),
            thread: panel.thread.clone(),
            edit,
            paired,
            pending,
            resume,
            error: None,
        });
    }

    pub(in super::super) fn retain_owners(&mut self, state: &AgentState) {
        Arc::make_mut(&mut self.0).retain(|draft| {
            state.threads().iter().any(|thread| {
                thread.thread == draft.thread && thread.conversation && thread.project.as_ref() == Some(&draft.project)
            })
        });
    }

    pub(in super::super) fn waiting_for(&self, key: &str) -> bool {
        self.0.iter().any(|draft| draft.waiting_for(key))
    }

    pub(in super::super) fn disconnect(&mut self) {
        for draft in Arc::make_mut(&mut self.0) {
            if let Some(form) = &mut draft.paired
                && form.pending.take().is_some()
            {
                draft.error = Some("Lever disconnected. Check the saved assignment before trying again.".into());
            }
        }
    }

    pub(in super::super) fn hear(&mut self, event: &GoalsEvent) {
        match event {
            GoalsEvent::Paired { serial, result } => {
                Arc::make_mut(&mut self.0).retain_mut(|draft| {
                    if let Some(form) = draft.paired.as_mut().filter(|f| f.pending == Some(*serial)) {
                        if let Err(message) = result {
                            form.pending = None;
                            draft.error = Some(message.clone());
                        } else {
                            return false;
                        }
                    }
                    true
                });
            }
            GoalsEvent::Saved(saved) if saved.version == GOAL_VERSION => {
                Arc::make_mut(&mut self.0).retain(|draft| {
                    draft.project != saved.project || draft.thread != saved.thread || !draft.waiting_for(&saved.key)
                });
            }
            GoalsEvent::Failed {
                request,
                message,
                unconfirmed,
            } => {
                if let Some(draft) = Arc::make_mut(&mut self.0)
                    .iter_mut()
                    .find(|draft| draft.waiting_for(request))
                {
                    if !unconfirmed {
                        draft.pending = None;
                    }
                    draft.error = Some(message.clone());
                }
            }
            _ => {}
        }
    }

    pub(in super::super) fn has_for(&self, panel: &GoalsPanel) -> bool {
        self.0.iter().any(|draft| draft.belongs_to(panel))
    }

    fn restore(&mut self, index: usize, panel: &mut GoalsPanel) {
        let draft = Arc::make_mut(&mut self.0).remove(index);
        panel.edit = draft.edit;
        panel.paired = draft.paired;
        panel.pending = draft.pending;
        panel.retry = panel.pending.is_some();
        panel.error = draft.error;
        let target = panel
            .paired
            .as_ref()
            .map(|f| f.goal.clone())
            .or_else(|| panel.edit.as_ref().and_then(|edit| edit.target.clone()))
            .or_else(|| match &panel.pending.as_ref()?.change {
                GoalChange::Stop {
                    goal,
                    expected_revision,
                }
                | GoalChange::Resume {
                    goal,
                    expected_revision,
                }
                | GoalChange::Finish {
                    goal,
                    expected_revision,
                }
                | GoalChange::Reopen {
                    goal,
                    expected_revision,
                } => Some(GoalTarget {
                    id: goal.clone(),
                    revision: *expected_revision,
                }),
                _ => None,
            });
        if target.is_some() {
            panel.selected = target;
        }
    }

    pub(super) fn open(&mut self, panel: &mut GoalsPanel, source: Option<GoalSource>) {
        if let Some(source) = source {
            self.begin(panel, GoalEdit::new(source));
        } else if let Some(index) = self.0.iter().rposition(|draft| draft.belongs_to(panel) && draft.resume) {
            self.restore(index, panel);
        }
    }

    pub(super) fn resume(&mut self, panel: &mut GoalsPanel) -> bool {
        let Some(index) = self.0.iter().position(|draft| draft.belongs_to(panel)) else {
            return false;
        };
        self.restore(index, panel);
        true
    }

    pub(super) fn begin(&mut self, panel: &mut GoalsPanel, edit: GoalEdit) {
        let prior = self.0.iter().position(|draft| {
            draft.belongs_to(panel)
                && draft.edit.as_ref().is_some_and(|saved| {
                    saved.target == edit.target
                        && saved.correct == edit.correct
                        && saved.source.turn == edit.source.turn
                        && (!panel.ready || saved.confirmed(&panel.rows, panel.latest.as_ref()))
                })
        });
        panel.error = None;
        if let Some(index) = prior {
            self.restore(index, panel);
        } else {
            panel.edit = Some(edit);
        }
    }
}
