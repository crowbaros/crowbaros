use super::{Broadcast, Log, RequestOutcome, Service, WireEvent, WireReply, error_outcome, store_failed};
use crate::project::ProjectError;
use crate::service::wire::PROJECTS_SUBSCRIPTION;
use crowbar_protocol::lever::{ChangeGoal, GOAL_VERSION, GoalActor, ProjectGoals};

fn refused(error: ProjectError, log: &mut Log) -> RequestOutcome {
    if let ProjectError::Storage(why) = &error {
        store_failed(log, why);
        error_outcome(error.code(), "Could not read or save goals. Try again.")
    } else {
        error_outcome(error.code(), error.message())
    }
}

impl Service {
    fn conversation_idle(&self, thread: &str) -> bool {
        self.session_wait(thread).is_none() && !self.busy_before_finish(thread)
    }

    pub(in crate::service) fn project_goals(&self, query: ProjectGoals, log: &mut Log) -> RequestOutcome {
        match self
            .recorded()
            .project_goals(&query, self.conversation_idle(&query.thread))
        {
            Ok(page) => RequestOutcome {
                reply: Some(WireReply::ProjectGoals(page).into()),
                ..Default::default()
            },
            Err(error) => refused(error, log),
        }
    }

    pub(in crate::service) fn change_goal(
        &mut self,
        request: &ChangeGoal,
        terminal: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        let actor = if terminal {
            GoalActor::Terminal
        } else {
            GoalActor::Drawer
        };
        let idle = self.conversation_idle(&request.thread);
        let saved = match self.record().change_goal(request, idle, actor) {
            Ok(saved) => saved,
            Err(error) => return refused(error, log),
        };
        let mut broadcasts = Vec::new();
        if !saved.replayed {
            broadcasts.push(Broadcast {
                thread_id: PROJECTS_SUBSCRIPTION.to_owned(),
                message: WireEvent::GoalsChanged {
                    version: GOAL_VERSION,
                    project: saved.project.clone(),
                    thread: saved.thread.clone(),
                }
                .into(),
            });
        }
        RequestOutcome {
            reply: Some(WireReply::GoalChanged(Box::new(saved)).into()),
            broadcasts,
            subscribe: None,
        }
    }
}
