use super::preview;
use crate::store::threads::{from_json, limited_to};
use crowbar_protocol::lever::{FleetPair, FleetTaskState, FleetTaskView, GoalAttention, GoalStatus, PairedGoalTask};
use rusqlite::Row;

pub(super) fn assignment(row: &Row<'_>) -> rusqlite::Result<Option<Box<PairedGoalTask>>> {
    let Some(summary) = row.get::<_, Option<String>>("fleet")? else {
        return Ok(None);
    };
    let mut view = from_json(row, "fleet", &summary)?;
    if let FleetTaskView::Outgoing {
        state,
        independent: false,
        ..
    } = &mut view
        && row.get::<_, bool>("stopping")?
    {
        *state = FleetTaskState::Stopping;
    }
    let pair: FleetPair = from_json(row, "pairing", &row.get::<_, String>("pairing")?)?;
    let link = row
        .get::<_, Option<String>>("saved_link")?
        .map(|saved| from_json(row, "saved_link", &saved))
        .transpose()?;
    let unlinked = match &view {
        FleetTaskView::Outgoing { goal: Some(goal), .. } => link.as_ref().is_none_or(|link| !goal.matches(&pair, link)),
        _ => false,
    };
    Ok(Some(Box::new(PairedGoalTask {
        origin: pair.local,
        unlinked,
        revision: row.get::<_, i64>("revision")? as u64,
        view,
        instance: row.get("instance")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
        access: limited_to(row)?,
        excerpt: preview(row.get("excerpt")?),
    })))
}

pub(super) fn attention(status: &GoalStatus, closed: u64, revision: u64) -> Option<(GoalAttention, String)> {
    use FleetTaskState::*;
    status
        .tasks
        .iter()
        .filter_map(|task| {
            let paired = task.paired.as_ref()?;
            let state = paired.view.status()?;
            if paired.independent() || paired.revision <= closed {
                return None;
            }
            let kind = match state {
                Question | LocalDecision => GoalAttention::Decision,
                Unconfirmed | Stopping | OutcomeUnknown | Unsent => GoalAttention::Waiting,
                _ => return None,
            };
            Some((kind, paired.next(revision).to_owned()))
        })
        .min_by_key(|(kind, _)| *kind)
}
