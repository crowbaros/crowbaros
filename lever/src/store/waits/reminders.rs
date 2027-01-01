use super::{AssignedTurn, Store, WaitRecord};
use crate::project::{FolderFingerprint, ProjectError};
use crowbar_protocol::lever::TaskChild;
use rusqlite::{OptionalExtension, params};

#[derive(PartialEq, Eq)]
pub(crate) enum ReminderTarget {
    Assigned {
        owner: AssignedTurn,
        independent: bool,
        pause_revision: Option<i64>,
    },
    Withdrawn,
}

impl ReminderTarget {
    pub(crate) fn owner(&self) -> Option<&AssignedTurn> {
        match self {
            Self::Assigned { owner, .. } => Some(owner),
            Self::Withdrawn => None,
        }
    }
}

pub(crate) struct UnsentReminder {
    pub(crate) owner: AssignedTurn,
    pub(crate) independent: bool,
    pub(crate) turn: u64,
    pub(crate) message: String,
    pub(crate) folder: Option<FolderFingerprint>,
    pub(crate) wait_id: String,
    pub(crate) held_access: bool,
}

impl Store {
    pub(crate) fn reminder_assignment(&self, wait: &WaitRecord) -> Result<Option<ReminderTarget>, String> {
        if wait.repeat || wait.kind != "time" {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT m.value,
                        CASE WHEN p.child_thread IS NOT NULL THEN
                            CASE WHEN p.current AND p.task_id=m.value THEN p.child_turn END
                        WHEN t.replaced_turn IS NULL AND NOT EXISTS (
                            SELECT 1 FROM meta WHERE key='task_retry:'||t.id) THEN t.child_turn END,
                        p.child_thread IS NOT NULL,
                        (SELECT CAST(value AS INTEGER) FROM meta WHERE key='pause_revision:'||t.group_id)
                 FROM waits w JOIN threads h ON h.id=w.thread_id
                 JOIN meta m ON m.key='wait_source:'||w.id
                 LEFT JOIN reminder_promotions p ON p.child_thread=w.thread_id
                 LEFT JOIN tasks t ON t.id=m.value AND t.child_thread=w.thread_id AND p.child_thread IS NULL
                 WHERE w.id=?1 AND w.thread_id=?2 AND w.kind='time' AND NOT w.repeat
                   AND w.pending IS NOT NULL AND w.held IS NULL
                   AND w.created_at=?3 AND w.next_at IS ?4 AND w.spec=?5
                   AND w.goal_source IS NULL AND w.retry_after_stop IS NULL AND NOT h.needs_handoff
                   AND coalesce(p.limited_to,t.limited_to,'parent')='parent' AND p.fleet IS NULL
                   AND NOT EXISTS (SELECT 1 FROM fleet_inbox WHERE task=m.value)
                   AND NOT EXISTS (SELECT 1 FROM fleet_outbox WHERE task=m.value)",
                params![wait.id, wait.thread_id, wait.created_at, wait.next_at, wait.spec],
                |row| {
                    let Some(turn) = row.get::<_, Option<i64>>(1)? else {
                        return Ok(ReminderTarget::Withdrawn);
                    };
                    Ok(ReminderTarget::Assigned {
                        owner: AssignedTurn {
                            task: row.get(0)?,
                            child: TaskChild {
                                thread: wait.thread_id.clone(),
                                turn: turn as u64,
                            },
                        },
                        independent: row.get(2)?,
                        pause_revision: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Could not read the reminder’s assignment. {e}"))
    }

    pub(crate) fn unsent_reminders(&self) -> Result<Vec<UnsentReminder>, String> {
        self.conn
            .prepare(
                "SELECT task,thread_id,assigned,turn_number,message,folder,wait_id,independent,
                        EXISTS (SELECT 1 FROM held_access WHERE turn_id=r.turn)
                 FROM unsent_reminders r ORDER BY turn",
            )
            .and_then(|mut query| {
                query
                    .query_map([], |row| {
                        Ok(UnsentReminder {
                            owner: AssignedTurn {
                                task: row.get(0)?,
                                child: TaskChild {
                                    thread: row.get(1)?,
                                    turn: row.get::<_, i64>(2)? as u64,
                                },
                            },
                            turn: row.get::<_, i64>(3)? as u64,
                            message: row.get(4)?,
                            folder: row.get::<_, Option<[u8; 32]>>(5)?.map(FolderFingerprint),
                            wait_id: row.get(6)?,
                            independent: row.get(7)?,
                            held_access: row.get(8)?,
                        })
                    })?
                    .collect()
            })
            .map_err(|e| format!("Could not read unsent reminders. {e}"))
    }

    pub(crate) fn promoted_reminder(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM unsent_reminders WHERE thread_id=?1 AND turn_number=?2 AND independent")
            .and_then(|mut query| query.exists(params![thread, turn as i64]))
            .map_err(|e| format!("Could not check the reminder’s promotion. {e}"))
    }

    pub(crate) fn begin_reminder_dispatch(
        &self,
        thread: &str,
        turn: u64,
        owner: &AssignedTurn,
        wait_id: &str,
    ) -> Result<bool, String> {
        if owner.child.thread != thread {
            return Ok(false);
        }
        self.with_full_sync(|| -> Result<bool, ProjectError> {
            let transaction = self.conn.unchecked_transaction()?;
            let owners = self.authority_owners(thread, turn).map_err(ProjectError::Storage)?;
            if owners.iter().any(|current| current.superseded || current.stopped) {
                return Ok(false);
            }
            let updated = transaction.execute(
                "UPDATE reminder_attempts SET attempted=1
                 WHERE wait_id=?5 AND task=?3 AND assigned=?4 AND NOT attempted
                   AND turn IN (
                     SELECT r.turn FROM unsent_reminders r
                     WHERE r.thread_id=?1 AND r.turn_number=?2
                       AND (r.independent OR (?6 AND EXISTS (
                         SELECT 1 FROM task_input_turns i JOIN tasks t ON t.id=i.task
                         JOIN threads h ON h.id=t.child_thread
                         WHERE i.turn=r.turn AND i.task=?3 AND t.child_thread=?1 AND t.child_turn=?4
                           AND t.limited_to='parent' AND NOT h.archived)))
                       AND NOT EXISTS (SELECT 1 FROM paused_assignments WHERE child_thread=?1))",
                params![
                    thread,
                    turn as i64,
                    owner.task,
                    owner.child.turn as i64,
                    wait_id,
                    !owners.is_empty()
                ],
            )?;
            transaction.commit()?;
            Ok(updated == 1)
        })
        .map_err(|e| format!("Could not save the reminder before sending it. {}", e.message()))
    }

    pub(crate) fn reminder_receipt(
        &self,
        thread: &str,
        turn: u64,
        owner: &AssignedTurn,
        wait_id: &str,
    ) -> Result<(), String> {
        if owner.child.thread != thread {
            return Ok(());
        }
        self.all_or_none("save the reminder receipt", || {
            let pending = self
                .conn
                .query_row(
                    "SELECT t.id FROM turns t JOIN reminder_attempts a ON a.turn=t.id
                     WHERE t.thread_id=?1 AND t.turn_number=?2 AND NOT t.prompted AND a.attempted
                       AND a.task=?3 AND a.assigned=?4 AND a.wait_id=?5",
                    params![thread, turn as i64, owner.task, owner.child.turn as i64, wait_id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| format!("Could not read the reminder receipt. {e}"))?;
            let Some(id) = pending else {
                return Ok(());
            };
            self.prompt_sent(thread, turn)?;
            self.conn
                .query_row("SELECT 1 FROM turns WHERE id=?1 AND prompted", [id], |_| Ok(()))
                .map_err(|e| format!("Could not confirm the reminder receipt. {e}"))
        })
    }
}
