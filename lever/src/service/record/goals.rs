use super::super::wire::unix_now;
use super::{Recorded, Recorder};
use crate::project::ProjectError;
use crowbar_protocol::lever::{ChangeGoal, GoalActor, GoalChanged, GoalPage, ProjectGoals};

impl Recorded<'_> {
    fn check_goal_owner(&self, project: &str, thread: &str) -> Result<(), ProjectError> {
        if !self.being_deleted(thread)
            && !self.holds_old_session(thread)
            && let Some(meta) = self.meta(thread).map_err(ProjectError::Storage)?
            && self.stored_project(thread, &meta.cwd)?.as_deref() == Some(project)
        {
            return Ok(());
        }
        Err(ProjectError::Changed("Reopen the project to check its conversation."))
    }

    pub(in crate::service) fn project_goals(&self, query: &ProjectGoals, idle: bool) -> Result<GoalPage, ProjectError> {
        self.check_goal_owner(&query.project, &query.thread)?;
        self.store.project_goals(query, idle)
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn change_goal(
        &self,
        request: &ChangeGoal,
        idle: bool,
        actor: GoalActor,
    ) -> Result<GoalChanged, ProjectError> {
        Recorded::new(self.store, self.journal, self.turns).check_goal_owner(&request.project, &request.thread)?;
        self.store.change_goal(request, idle, actor, unix_now())
    }
}
