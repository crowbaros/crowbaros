use super::*;
use compare::CopyEdits;

struct Proposal {
    task: String,
    remaining: BTreeSet<String>,
}

pub(super) fn stale(
    book: &Book,
    project: &str,
    point: &str,
    mut later_work: impl FnMut(&str, &str, &str, i64, Option<&str>) -> Result<bool>,
) -> Result<BTreeSet<String>> {
    let mut query = book.conn.prepare(
        "SELECT s.value->>'$.copy',s.value->>'$.task',e.value,s.value->>'$.folder.path'
         FROM integrations i JOIN json_each(i.receipt,'$.sources') s
         LEFT JOIN json_each(i.receipt,'$.copy_edits') e ON e.key=s.value->>'$.copy'
         WHERE i.project=?1 AND i.point=?2",
    )?;
    let mut rows = query.query(params![project, point])?;
    let mut stale = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let copy: String = row.get(0)?;
        let task: Option<String> = row.get(1)?;
        let path: String = row.get(3)?;
        let Some(edits) = row
            .get::<_, Option<String>>(2)?
            .and_then(|value| serde_json::from_str::<CopyEdits>(&value).ok())
        else {
            continue;
        };
        let Some(watermark) = edits.turn_watermark else {
            continue;
        };
        if later_work(project, &copy, &path, watermark, task.as_deref())? {
            stale.insert(copy);
        }
    }
    Ok(stale)
}

impl Proposal {
    fn new(task: Option<&str>, edits: Option<&CopyEdits>) -> Option<Self> {
        let edits = edits.filter(|edits| !edits.pending && edits.turn_watermark.is_some())?;
        Some(Self {
            task: task?.to_owned(),
            remaining: edits.contributed.union(&edits.remaining).cloned().collect(),
        })
    }
}

pub(super) fn inspect(book: &Book, plan: &Plan, receipt: &mut IntegrationReceipt) -> Result<()> {
    if plan.goal_points.is_empty() {
        return Ok(());
    }
    receipt.more_applications = plan.goal_points.len() > RECENT_APPLICATIONS;
    let recent = &plan.goal_points[..plan.goal_points.len().min(RECENT_APPLICATIONS)];
    let points = serde_json::to_string(recent).map_err(|_| missing())?;
    let mut query = book.conn.prepare(
        "SELECT s.value->>'$.copy',s.value->>'$.task',i.point=?2,
            i.receipt->>'$.state' IN ('applied','interrupted'),
            i.receipt->>'$.state'='interrupted' OR EXISTS(
                SELECT 1 FROM points p WHERE p.parent=i.point AND (p.ended=0 OR p.id<>('apply-'||i.point))),
            e.value
         FROM integrations i JOIN json_each(i.receipt,'$.sources') s
         LEFT JOIN json_each(i.receipt,'$.copy_edits') e ON e.key=s.value->>'$.copy'
         WHERE i.project=?1 AND i.point IN (SELECT value FROM json_each(?3))
         ORDER BY i.number DESC",
    )?;
    let mut rows = query.query(params![plan.project.id, receipt.point, points])?;
    let mut proposals = BTreeMap::new();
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
        let proposal = proposals
            .entry(copy)
            .or_insert_with(|| Proposal::new(task.as_deref(), edits.as_ref()));
        let Some(pending) = proposal.as_mut().filter(|pending| !pending.remaining.is_empty()) else {
            continue;
        };
        let Some(edits) = edits else {
            *proposal = None;
            continue;
        };
        if !pending.remaining.is_disjoint(&edits.contributed) && (!open || interrupted || task.is_none()) {
            *proposal = None;
            continue;
        }
        for edit in edits.contributed {
            pending.remaining.remove(&edit);
        }
    }
    receipt.fully_selected_tasks = proposals
        .into_iter()
        .filter_map(|(copy, proposal)| {
            let proposal = proposal?;
            proposal.remaining.is_empty().then_some((copy, proposal.task))
        })
        .collect();
    Ok(())
}
