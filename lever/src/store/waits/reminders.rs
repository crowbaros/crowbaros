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
    Handoff {
        owner: AssignedTurn,
        folder_id: String,
    },
    Withdrawn,
}

pub(crate) struct UnsentReminder {
    pub(crate) owner: AssignedTurn,
    pub(crate) independent: bool,
    pub(crate) turn: u64,
    pub(crate) message: String,
    pub(crate) folder: Option<FolderFingerprint>,
    pub(crate) wait_id: String,
    pub(crate) held_access: bool,
    pub(crate) retired: bool,
}

impl Store {
    pub(crate) fn reminder_assignment(&self, wait: &WaitRecord) -> Result<Option<ReminderTarget>, String> {
        if wait.repeat || wait.kind != "time" {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT a.task,a.child_turn,a.independent,a.pause_revision,a.handoff,a.promotion_folder
                 FROM waits w JOIN reminder_admissions a ON a.id=w.id
                 WHERE w.id=?1 AND w.thread_id=?2
                   AND w.pending IS NOT NULL AND w.held IS NULL
                   AND w.created_at=?3 AND w.next_at IS ?4 AND w.spec=?5",
                params![wait.id, wait.thread_id, wait.created_at, wait.next_at, wait.spec],
                |row| {
                    let Some(turn) = row.get::<_, Option<i64>>(1)? else {
                        return Ok(ReminderTarget::Withdrawn);
                    };
                    let owner = AssignedTurn {
                        task: row.get(0)?,
                        child: TaskChild {
                            thread: wait.thread_id.clone(),
                            turn: turn as u64,
                        },
                    };
                    if row.get::<_, bool>(4)? {
                        return Ok(ReminderTarget::Handoff {
                            owner,
                            folder_id: row.get(5)?,
                        });
                    }
                    Ok(ReminderTarget::Assigned {
                        owner,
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
                        EXISTS (SELECT 1 FROM held_access WHERE turn_id=r.turn),retired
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
                            retired: row.get(9)?,
                        })
                    })?
                    .collect()
            })
            .map_err(|e| format!("Could not read unsent reminders. {e}"))
    }

    pub(in crate::store) fn retire_reminder_session(&self, thread: &str) -> Result<(), String> {
        let pending = self
            .conn
            .query_row(
                "SELECT r.turn, h.harness_instance FROM unsent_reminders r JOIN threads h ON h.id=r.thread_id
                 WHERE r.thread_id=?1 AND NOT r.needs_handoff AND NOT h.needs_history",
                [thread],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| format!("Could not check the unsent reminder. {e}"))?;
        if let Some((turn, instance)) = pending {
            self.conn
                .query_row(
                    "UPDATE reminder_attempts SET retired_instance=?2 WHERE turn=?1 AND NOT attempted RETURNING turn",
                    params![turn, instance],
                    |_| Ok(()),
                )
                .map_err(|e| format!("Could not save the reminder’s session change. {e}"))?;
        }
        Ok(())
    }

    pub(crate) fn reminder_access_choice(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM unsent_reminders r
                 JOIN turns t ON t.id=r.turn JOIN threads h ON h.id=r.thread_id
                 JOIN requests q ON q.id=(
                   SELECT id FROM requests WHERE thread_id=r.thread_id AND turn_number=r.turn_number
                     AND kind='choose-access' ORDER BY seq DESC, rowid DESC LIMIT 1)
                 WHERE r.thread_id=?1 AND r.turn_number=?2 AND t.mode=h.mode
                   AND h.mode_named AND h.access_config IS NULL
                   AND q.state='answered' AND q.answer IN (h.mode,'remember-'||h.mode)",
            )
            .and_then(|mut query| query.exists(params![thread, turn as i64]))
            .map_err(|e| format!("Could not check the reminder’s access choice. {e}"))
    }

    pub(crate) fn promoted_reminder(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM unsent_reminders WHERE thread_id=?1 AND turn_number=?2
                   AND independent AND (NOT needs_handoff OR retired)",
            )
            .and_then(|mut query| query.exists(params![thread, turn as i64]))
            .map_err(|e| format!("Could not check the reminder’s promotion. {e}"))
    }

    pub(crate) fn begin_reminder_dispatch(
        &self,
        thread: &str,
        turn: u64,
        owner: &AssignedTurn,
        wait_id: &str,
        with_history: bool,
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
            let eligible = "SELECT r.turn FROM unsent_reminders r
                 WHERE r.thread_id=?1 AND r.turn_number=?2 AND r.task=?3 AND r.assigned=?4 AND r.wait_id=?5
                   AND (NOT r.needs_handoff OR (?7 AND r.retired))
                   AND (r.independent OR (?6 AND EXISTS (
                     SELECT 1 FROM task_input_turns i JOIN local_reminder_tasks t ON t.id=i.task
                     WHERE i.turn=r.turn AND i.task=?3 AND t.child_thread=?1 AND t.child_turn=?4
                       AND NOT t.archived)))
                   AND NOT EXISTS (SELECT 1 FROM paused_assignments WHERE child_thread=?1)";
            let binding = params![
                thread,
                turn as i64,
                owner.task,
                owner.child.turn as i64,
                wait_id,
                !owners.is_empty(),
                with_history
            ];
            let updated = transaction.execute(
                &format!("UPDATE reminder_attempts SET attempted=1 WHERE turn IN ({eligible})"),
                binding,
            )?;
            if updated == 0 && transaction.prepare(eligible)?.exists(binding)? {
                return Err(ProjectError::Storage(
                    "The reminder is still waiting to be sent.".into(),
                ));
            }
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
