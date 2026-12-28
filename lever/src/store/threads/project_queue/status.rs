use super::{ATTACHED, HELD_BACK, PROJECT_TASKS, Store, YIELDED, failed, ready_for_place};
use crowbar_protocol::lever::{
    DelegationSettings, PREPARING_COPY, ProjectAssignment, ProjectLimitSource, ProjectQueue, StartNeed, project_wait,
};

const PER_SECTION: usize = 32;

impl Store {
    pub(crate) fn project_queue(
        &self,
        project: &str,
        settings: Option<&DelegationSettings>,
        unavailable: &[&str],
    ) -> Result<ProjectQueue, String> {
        let source = match settings {
            Some(s) if s.project_limits.contains_key(project) => ProjectLimitSource::Project,
            Some(_) => ProjectLimitSource::Default,
            None => ProjectLimitSource::Unavailable,
        };
        let limit = settings.map(|s| s.project_limit(project));
        let ready = ready_for_place();
        let mut query = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,b.value IS NULL AS unbound,t.id,substr(coalesce(t.purpose,g.purpose),1,512),
                    ({ATTACHED} AND NOT {YIELDED}) AS running,({ready}) AS ready,
                    (SELECT goal FROM goal_group_origins WHERE group_id=g.id) AS goal,
                    (SELECT revision FROM goal_group_origins WHERE group_id=g.id) AS revision,
                    {HELD_BACK} AS held,
                    EXISTS(SELECT 1 FROM preparing_task_copies c WHERE c.task=t.id) AS preparing,
                    EXISTS(SELECT 1 FROM resting_task_copies c WHERE c.task=t.id) AS resting
             {PROJECT_TASKS}
               AND (({ATTACHED}) OR t.id IN (SELECT task FROM waiting_tasks))
             ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?;
        let mut rows = query.query([project]).map_err(failed)?;
        let mut running = 0;
        let mut waiting = 0;
        let mut position = 0;
        let mut goals = 0;
        let mut others = 0;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next().map_err(failed)? {
            let parent: String = row.get(0).map_err(failed)?;
            if row.get::<_, bool>("unbound").map_err(failed)?
                && self.delegation_project(&parent)?.as_deref() != Some(project)
            {
                continue;
            }
            let has_place: bool = row.get("running").map_err(failed)?;
            if has_place {
                running += 1;
            } else {
                waiting += 1;
            }
            let ready: bool = row.get("ready").map_err(failed)?;
            position += usize::from(ready);
            let goal: Option<String> = row.get("goal").map_err(failed)?;
            let count = if goal.is_some() { &mut goals } else { &mut others };
            if *count >= PER_SECTION || !self.visible_parent(&parent, project, unavailable)? {
                continue;
            }
            *count += 1;
            let task = row.get::<_, String>(2).map_err(failed)?;
            let waiting_for = if has_place {
                None
            } else if row.get::<_, bool>("preparing").map_err(failed)? {
                Some(PREPARING_COPY.into())
            } else if row.get::<_, bool>("resting").map_err(failed)? {
                Some("Waiting to try the copy again".into())
            } else if ready {
                None
            } else {
                Some(self.held_work(&task, &row.get::<_, String>("held").map_err(failed)?, limit)?)
            };
            tasks.push(ProjectAssignment {
                task,
                parent,
                purpose: super::super::single_line_preview(row.get(3).map_err(failed)?)
                    .filter(|line| !crowbar_protocol::lever::note_hides_text(line)),
                goal,
                revision: row.get::<_, Option<i64>>("revision").map_err(failed)?.map(|n| n as u64),
                position: ready.then_some(position),
                waiting_for,
            });
        }
        for member in &mut tasks {
            if let Some(position) = member.position
                && member.waiting_for.is_none()
            {
                member.waiting_for = Some(match limit {
                    None => "Check Lever Settings to start this task.".into(),
                    Some(n) if position > usize::from(n).saturating_sub(running) => project_wait(n),
                    Some(_) => "Checking the assignment before it starts".into(),
                });
            }
        }
        Ok(ProjectQueue {
            running,
            waiting,
            limit,
            source,
            tasks,
        })
    }

    fn visible_parent(&self, parent: &str, project: &str, unavailable: &[&str]) -> Result<bool, String> {
        let origin = self.lineage(parent)?.origin;
        if unavailable.contains(&parent) || unavailable.contains(&origin.as_str()) {
            return Ok(false);
        }
        self.conn
            .prepare_cached(
                "SELECT 1 FROM threads t JOIN projects p ON p.id=t.project_id
                 JOIN threads parent ON parent.id=?3
                 WHERE t.id=?1 AND p.id=?2 AND p.archive_id IS NULL
                   AND NOT t.archived AND t.project_choices IS NULL AND t.project_state IN ('chosen','matched')
                   AND NOT parent.archived AND parent.project_choices IS NULL
                   AND (parent.project_id IS NULL OR parent.project_id=p.id AND parent.project_state IN ('chosen','matched'))
                   AND NOT EXISTS(SELECT 1 FROM thread_sides WHERE child IN (t.id,parent.id) AND independent=0)",
            )
            .and_then(|mut query| query.exists([origin.as_str(), project, parent]))
            .map_err(failed)
    }

    fn held_work(&self, id: &str, held: &str, limit: Option<u8>) -> Result<String, String> {
        let (_, mut task) = self.assigned_task(id)?;
        if task.child.is_some() {
            if let Some(below) = &mut task.delegates
                && below.project_limit.is_some()
            {
                below.project_limit = limit;
            }
            return Ok(task
                .delegates_status()
                .unwrap_or_else(|| "Waiting for its delegates".into()));
        }
        task.needs = match held {
            "stopped" => Some(StartNeed::Message),
            "broken-off" => Some(StartNeed::Decision),
            _ => task.needs,
        };
        if task.project_limit.is_some() {
            task.project_limit = limit;
        }
        Ok(task.wait_status().unwrap_or_else(|| "Waiting to start".into()))
    }
}
