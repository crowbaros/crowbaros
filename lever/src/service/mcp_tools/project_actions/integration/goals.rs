use super::{
    Caller, IntegrateCopies, IntegrationAction, IntegrationResult, RequestOutcome, Service, invalid, project_error,
    refused,
};
use crate::project::recovery::integration::Source;
use crowbar_protocol::lever::{GoalState, GoalWork, IntegrationGoal, IntegrationReceipt};

const STALE: &str = "Check the goal’s current instructions and review the saved result again.";

fn caller_goal(service: &Service, caller: &Caller, goal: Option<&IntegrationGoal>) -> Result<(), RequestOutcome> {
    if let Caller::Main(source) = caller {
        let scoped = service
            .recorded()
            .integration_turn(&source.thread, source.caller.turn)
            .map_err(project_error)?;
        if goal.is_some_and(|g| g.thread != source.thread)
            || scoped.is_some_and(|work| Some(work) != goal.map(IntegrationGoal::work))
        {
            return Err(refused(STALE));
        }
    }
    Ok(())
}

pub(in super::super) fn check(
    service: &Service,
    caller: &Caller,
    project: &str,
    point: &str,
    expected: Option<&GoalWork>,
) -> Result<Option<Box<IntegrationGoal>>, RequestOutcome> {
    let saved = service.recorded().applied_goal(project, point).map_err(project_error)?;
    if expected.is_some_and(|work| saved.as_ref().is_none_or(|goal| *work != goal.work()))
        || saved.as_ref().is_some_and(|goal| {
            goal.state != GoalState::Open || (goal.revision != goal.current_revision && expected.is_none())
        })
    {
        return Err(refused(STALE));
    }
    caller_goal(service, caller, saved.as_ref())?;
    Ok(saved.map(Box::new))
}

pub(super) fn selection(
    service: &Service,
    project: &str,
    request: &IntegrateCopies,
    sources: &[Source],
    caller: &Caller,
) -> Result<Option<Box<IntegrationGoal>>, RequestOutcome> {
    let record = service.recorded();
    let expected = request.goal.as_ref();
    match &request.action {
        IntegrationAction::Inspect { point }
        | IntegrationAction::Review { point }
        | IntegrationAction::Recover { point, .. } => {
            let goal = record.applied_goal(project, point);
            if expected.is_some() || matches!(request.action, IntegrationAction::Inspect { .. }) {
                let saved = goal.map_err(project_error)?.ok_or_else(|| refused(STALE))?;
                if expected.is_some_and(|work| *work != saved.work()) {
                    return Err(refused(STALE));
                }
                return Ok(Some(Box::new(saved)));
            }
            return Ok(goal.ok().flatten().map(Box::new));
        }
        IntegrationAction::History { .. } if expected.is_some() => {
            return Err(invalid("Choose a recovery point to review a goal’s result."));
        }
        _ => {}
    }
    let mut origins = Vec::new();
    let mut unscoped = false;
    for source in sources {
        let assignments = record.copy_goals(&source.copy.id).map_err(project_error)?;
        unscoped |= assignments.is_empty() || assignments.iter().any(Option::is_none);
        for work in assignments.into_iter().flatten() {
            if expected.is_some_and(|selected| selected.goal != work.goal) {
                return Err(refused(
                    "This copy belongs to another goal. Review its assignment before choosing changes.",
                ));
            }
            origins.push(work);
        }
    }
    let common = origins
        .first()
        .filter(|first| !unscoped && origins.iter().all(|origin| origin == *first));
    if expected.is_none() && common.is_none() && !origins.is_empty() {
        return Err(refused(
            "These copies don’t share one goal revision. Review their assignments and choose a goal before comparing.",
        ));
    }
    let goal = expected
        .or(common)
        .map(|work| record.integration_goal(project, work))
        .transpose()
        .map_err(project_error)?;
    caller_goal(service, caller, goal.as_ref())?;
    Ok(goal.map(Box::new))
}

pub(super) fn attach(service: &Service, result: &mut IntegrationResult) {
    let link = |receipt: &mut IntegrationReceipt| {
        receipt.goal = service
            .recorded()
            .applied_goal(&receipt.project, &receipt.point)
            .ok()
            .flatten()
            .map(Box::new);
    };
    match result {
        IntegrationResult::Receipt(receipt) => link(receipt),
        IntegrationResult::History { receipts, .. } => receipts.iter_mut().for_each(link),
        _ => {}
    }
}
