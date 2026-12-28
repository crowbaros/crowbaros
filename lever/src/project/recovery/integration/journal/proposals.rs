use super::*;
use compare::CopyEdits;

pub(super) fn inspect(book: &Book, plan: &Plan, receipt: &mut IntegrationReceipt) -> Result<Vec<SelectedCopy>> {
    if plan.goal_points.is_empty() {
        return Ok(Vec::new());
    }
    receipt.more_applications = plan.goal_points.len() > RECENT_APPLICATIONS;
    let recent = &plan.goal_points[..plan.goal_points.len().min(RECENT_APPLICATIONS)];
    let points = serde_json::to_string(recent).map_err(|_| missing())?;
    let mut query = book.conn.prepare(
        "SELECT s.value->>'$.copy',s.value->>'$.task',i.point=?2,
            i.receipt->>'$.state' IN ('applied','interrupted'),
            i.receipt->>'$.state'='interrupted' OR EXISTS(
                SELECT 1 FROM points p WHERE p.parent=i.point AND (p.ended=0 OR p.id<>('apply-'||i.point))),
            e.value,s.value->>'$.folder.path'
         FROM integrations i JOIN json_each(i.receipt,'$.sources') s
         LEFT JOIN json_each(i.receipt,'$.copy_edits') e ON e.key=s.value->>'$.copy'
         WHERE i.project=?1 AND i.point IN (SELECT value FROM json_each(?3))
         ORDER BY i.number DESC",
    )?;
    let mut rows = query.query(params![plan.project.id, receipt.point, points])?;
    let mut latest = BTreeSet::new();
    let mut proposals = Vec::new();
    let mut written = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let copy: String = row.get(0)?;
        let task: Option<String> = row.get(1)?;
        let here: bool = row.get(2)?;
        let open: bool = row.get(3)?;
        let interrupted: bool = row.get(4)?;
        if open && !here {
            if !receipt.other_applications.contains_key(&copy)
                && let Some(task) = &task
            {
                receipt.other_application_tasks.insert(copy.clone(), task.clone());
            }
            let state = receipt
                .other_applications
                .entry(copy.clone())
                .or_insert(IntegrationState::Applied);
            if interrupted {
                *state = IntegrationState::Interrupted;
            }
        }
        let edits = row
            .get::<_, Option<String>>(5)?
            .and_then(|value| serde_json::from_str::<CopyEdits>(&value).ok())
            .filter(|edits| {
                (1..=MAX_CHANGES).contains(&(edits.contributed.len() + edits.remaining.len()))
                    && edits.contributed.is_disjoint(&edits.remaining)
            });
        let newest = latest.insert(copy.clone());
        let Some(edits) = edits else {
            continue;
        };
        let applied = open && !interrupted && task.is_some();
        for version in &edits.contributed {
            written.entry(version.clone()).or_insert(applied);
        }
        if newest
            && applied
            && !edits.pending
            && let (Some(task), Some(through_turn)) = (task, edits.turn_watermark)
        {
            let source = SelectedCopy {
                copy,
                task,
                path: row.get(6)?,
                through_turn,
            };
            proposals.push((source, edits));
        }
    }
    Ok(proposals
        .into_iter()
        .filter_map(|(source, edits)| {
            edits
                .contributed
                .iter()
                .chain(&edits.remaining)
                .all(|edit| written.get(edit) == Some(&true))
                .then_some(source)
        })
        .collect())
}
