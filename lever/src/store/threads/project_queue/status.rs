use super::{ATTACHED, HELD_BACK, PROJECT_TASKS, Store, YIELDED, failed, ready_for_place};
use crate::store::AssignmentProgress;
use crowbar_protocol::lever::{
    DelegationSettings, FleetTaskState, PREPARING_COPY, PauseState, ProjectAssignment, ProjectLimitSource,
    ProjectQueue, StartNeed, project_wait,
};

const PER_SECTION: usize = 32;

fn purpose(raw: Option<String>) -> Option<String> {
    super::super::single_line_preview(raw).filter(|line| !crowbar_protocol::lever::note_hides_text(line))
}

impl Store {
    pub(crate) fn project_queue(
        &self,
        project: &str,
        settings: Option<&DelegationSettings>,
        unavailable: &[&str],
        progress: impl Fn(&str, u64) -> Option<AssignmentProgress>,
    ) -> Result<ProjectQueue, String> {
        let source = match settings {
            Some(s) if s.project_limits.contains_key(project) => ProjectLimitSource::Project,
            Some(_) => ProjectLimitSource::Default,
            None => ProjectLimitSource::Unavailable,
        };
        let limit = settings.map(|s| s.project_limit(project));
        if !self
            .conn
            .prepare_cached(&format!("SELECT 1 {PROJECT_TASKS} LIMIT 1"))
            .and_then(|mut q| q.exists([project]))
            .map_err(failed)?
        {
            return Ok(ProjectQueue {
                running: 0,
                waiting: 0,
                waiting_with_place: 0,
                limit,
                source,
                tasks: Vec::new(),
            });
        }
        let ready = ready_for_place();
        let mut query = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,b.value IS NULL AS unbound,t.id,
                    CASE WHEN g.note_input IS NULL THEN substr(coalesce(t.purpose,g.purpose),1,512) END,
                    ({ATTACHED} AND NOT {YIELDED}) AS running,({ready}) AS ready,
                    (SELECT goal FROM goal_group_origins WHERE group_id=g.id) AS goal,
                    (SELECT revision FROM goal_group_origins WHERE group_id=g.id) AS revision,
                    {HELD_BACK} AS held,
                    EXISTS(SELECT 1 FROM preparing_task_copies c WHERE c.task=t.id) AS preparing,
                    EXISTS(SELECT 1 FROM resting_task_copies c WHERE c.task=t.id) AS resting,
                    EXISTS(SELECT 1 FROM project_start_checks c WHERE c.task=t.id AND c.waiting_for IS NULL) AS checking,
                    (SELECT waiting_for FROM project_start_checks WHERE task=t.id) AS deferred,
                    t.last_start_failed,
                    t.child_thread IS NOT NULL AND EXISTS (SELECT 1 FROM tasks_asking a WHERE a.task=t.id) AS asking,
                    t.child_thread, t.child_turn,
                    EXISTS (SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.turn_number=t.child_turn
                         AND c.origin IN ('assignment','task-result') AND c.state='working' AND NOT c.prompted) AS no_receipt
             {PROJECT_TASKS}
               AND (({ATTACHED}) OR t.id IN (SELECT task FROM waiting_tasks))
             ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?;
        let mut rows = query.query([project]).map_err(failed)?;
        let mut running = 0;
        let mut waiting = 0;
        let mut waiting_with_place = 0;
        let mut checking = 0;
        let mut queued = 0;
        let mut behind = Vec::new();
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
            let task = row.get::<_, String>(2).map_err(failed)?;
            let held: String = row.get("held").map_err(failed)?;
            let held_place = if !has_place {
                None
            } else if held == "paused" {
                let task = self.assigned_task(&task)?.1;
                task.pause
                    .filter(|pause| matches!(pause.state, PauseState::Paused | PauseState::Waiting))
                    .and_then(|_| task.pause_status())
                    .map(str::to_owned)
            } else if row.get::<_, bool>("asking").map_err(failed)? {
                Some("Waiting for you".into())
            } else if let Some(thread) = row.get::<_, Option<String>>("child_thread").map_err(failed)? {
                let turn = row.get::<_, i64>("child_turn").map_err(failed)? as u64;
                match progress(&thread, turn) {
                    Some(AssignmentProgress::Saving) => Some("Saving the result".into()),
                    _ if row.get::<_, bool>("last_start_failed").map_err(failed)? => self.occupied_wait(&task)?,
                    None if row.get::<_, bool>("no_receipt").map_err(failed)? => Some("Waiting to start".into()),
                    _ => None,
                }
            } else {
                self.occupied_wait(&task)?
            };
            if has_place && held_place.is_none() {
                running += 1;
            } else {
                waiting += 1;
                waiting_with_place += usize::from(has_place);
            }
            let eligible = row.get::<_, bool>("ready").map_err(failed)?;
            let deferred: Option<String> = row.get("deferred").map_err(failed)?;
            let ready = eligible && deferred.is_none();
            let reserved = row.get::<_, bool>("checking").map_err(failed)?;
            let position = ready.then(|| {
                let place = if reserved { &mut checking } else { &mut queued };
                *place += 1;
                *place
            });
            let goal: Option<String> = row.get("goal").map_err(failed)?;
            let count = if goal.is_some() { &mut goals } else { &mut others };
            if *count >= PER_SECTION || !self.visible_parent(&parent, project, unavailable)? {
                continue;
            }
            *count += 1;
            let waiting_for = if has_place {
                held_place.map(|why| format!("Holding a project place · {why}"))
            } else if held != "free" {
                Some(self.held_work(&task, &held, limit)?)
            } else if row.get::<_, bool>("resting").map_err(failed)? {
                Some("Waiting to try the copy again".into())
            } else if !eligible {
                Some(self.held_work(&task, &held, limit)?)
            } else if deferred.is_some() {
                deferred
            } else {
                row.get::<_, bool>("preparing")
                    .map_err(failed)?
                    .then(|| PREPARING_COPY.into())
            };
            if ready && !reserved {
                behind.push(tasks.len());
            }
            tasks.push(ProjectAssignment {
                task,
                parent,
                purpose: purpose(row.get(3).map_err(failed)?),
                goal,
                revision: row.get::<_, Option<i64>>("revision").map_err(failed)?.map(|n| n as u64),
                position,
                waiting_for,
            });
        }
        for index in behind {
            if let Some(position) = &mut tasks[index].position {
                *position += checking;
            }
        }
        for member in &mut tasks {
            if let Some(position) = member.position
                && member.waiting_for.is_none()
            {
                member.waiting_for = Some(match limit {
                    None => "Check Lever Settings to start this task.".into(),
                    Some(n) if position > usize::from(n).saturating_sub(running + waiting_with_place) => {
                        project_wait(n)
                    }
                    Some(_) if position <= checking => "Checking the assignment before it starts".into(),
                    Some(_) => "Waiting for a start check".into(),
                });
            }
        }
        Ok(ProjectQueue {
            running,
            waiting,
            waiting_with_place,
            limit,
            source,
            tasks,
        })
    }

    fn occupied_wait(&self, id: &str) -> Result<Option<String>, String> {
        let (_, task) = self.assigned_task(id)?;
        let reason = match task
            .fleet
            .as_deref()
            .and_then(crowbar_protocol::lever::FleetTaskView::status)
        {
            Some(FleetTaskState::Unsent) => Some("Not sent. Start with fleet sync.".into()),
            Some(FleetTaskState::Working) => None,
            Some(state) => Some(state.label().into()),
            None => task.retry_reason(),
        };
        Ok(reason)
    }

    fn visible_parent(&self, parent: &str, project: &str, unavailable: &[&str]) -> Result<bool, String> {
        let above = self.threads_above(parent)?;
        let origin = above.last().map_or(parent, String::as_str);
        let mut visible = self
            .conn
            .prepare_cached(
                "SELECT 1 FROM threads t JOIN projects p ON p.id=?2
             WHERE t.id=?1 AND p.visibility='visible' AND p.archive_id IS NULL
               AND NOT t.archived AND t.project_choices IS NULL
               AND (t.project_id=p.id AND t.project_state IN ('chosen','matched') OR t.id<>?3 AND t.project_id IS NULL)
               AND NOT EXISTS(SELECT 1 FROM thread_sides WHERE child=t.id AND independent=0)",
            )
            .map_err(failed)?;
        for thread in std::iter::once(parent).chain(above.iter().map(String::as_str)) {
            if unavailable.contains(&thread) || !visible.exists([thread, project, origin]).map_err(failed)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn held_work(&self, id: &str, held: &str, limit: Option<u8>) -> Result<String, String> {
        let (_, mut task) = self.assigned_task(id)?;
        if let Some(status) = task.pause_status() {
            return Ok(status.into());
        }
        if task.child.is_some() {
            if let Some(below) = &mut task.delegates
                && below.project_limit.is_some()
            {
                if limit.is_none() && below.awaited && !below.stop_unconfirmed && below.pending_stops.is_empty() {
                    return Ok("Waiting for a project place to answer. Check Lever Settings.".into());
                }
                below.project_limit = limit;
            }
            return Ok(task
                .delegates_status()
                .unwrap_or_else(|| "Waiting for its delegates".into()));
        }
        task.needs = match held {
            "instruction" => return Ok("Waiting for the newer message in the parent thread.".into()),
            "stopped" => Some(StartNeed::Message),
            "broken-off" => Some(StartNeed::Decision),
            _ => task.needs,
        };
        if task.project_limit.is_some() {
            if limit.is_some() {
                task.project_limit = limit;
            } else if task.needs.is_none()
                && task
                    .after
                    .iter()
                    .all(|a| a.state == crowbar_protocol::lever::TaskState::Done)
            {
                return Ok("Check Lever Settings to start this task.".into());
            }
        }
        for prerequisite in &mut task.after {
            prerequisite.purpose = purpose(prerequisite.purpose.take());
        }
        Ok(task.wait_status().unwrap_or_else(|| "Waiting to start".into()))
    }
}
