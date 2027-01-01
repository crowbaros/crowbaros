//! Turn records, streaming answers, acts, steers, queued messages, notes, and requests.

mod changes;
mod generated_images;
mod overlap;
mod shared_pictures;
mod videos;
mod viewed_images;

pub(crate) use overlap::{full_path, meeting};
pub(crate) use shared_pictures::{MAX_SHARED_PICTURES, PictureDigest};

use super::records::*;
use super::schema::{STATE_WHEN_LOST, TURN_WHEN_LOST, end_lost_turns};
use super::{GoalWake, NoteInput, Store, WaitRecord};
use crate::project::FolderFingerprint;
use crate::sys;
use crowbar_protocol::lever::{
    ActState, CompactionState, MessageSender, QueuedState, RequestState, SubagentState, ThreadChoice, ThreadRequest,
    TurnDelegate, TurnFailure, TurnOrigin, TurnState,
};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, HashMap};

pub(super) use viewed_images::ActOwner;

pub use crowbar_protocol::lever::ANSWER_BREAK;

/// An act as the record has it: its ID, its turn, its kind, title, state,
/// and detail, and where in the answer it falls.
type ExistingAct = (
    String,
    u64,
    String,
    String,
    ActState,
    Option<String>,
    Option<u64>,
    Option<u64>,
);

type ExistingCompaction = (String, String, i64, u64, u64);
type ThreadCompactionRow = (u64, String, i64, u64, u64);

/// Records that SQLite still considered working when a harness stopped.
pub(crate) struct InterruptedThreadWork {
    pub(crate) turns: Vec<(u64, TurnState)>,
    pub(crate) subagents: Vec<(u64, SubagentRecord)>,
    pub(crate) compactions: Vec<(u64, CompactionRecord)>,
}

#[derive(Debug)]
pub(crate) enum BeginTurnError {
    RetryChanged,
    Storage(String),
}

impl From<String> for BeginTurnError {
    fn from(message: String) -> Self {
        Self::Storage(message)
    }
}

/// Serialized JSON metadata for image and document attachments persisted with a turn.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TurnAttachments<'a> {
    pub(crate) private_activity: bool,
    pub queued_id: Option<&'a str>,
    pub(crate) sent_by: Option<MessageSource>,
    pub(crate) has_quotes: bool,
    pub draft_key: Option<&'a str>,
    pub(crate) linked: Option<&'a super::LinkedMessage>,
    pub(crate) conversation: Option<&'a super::ConversationSend>,
    pub images: Option<&'a str>,
    pub documents: Option<&'a str>,
    pub delegate: Option<&'a str>,
    pub origin: Option<&'a TurnOrigin>,
    /// Whether the person wrote the message or sends their own again.
    pub from_person: bool,
    /// The turn whose message this one sends again.
    pub retried_turn: Option<u64>,
    pub(crate) retry_wait: Option<&'a WaitRecord>,
    pub(crate) catalog_folder: Option<FolderFingerprint>,
    pub(crate) copy: Option<(
        &'a crowbar_protocol::lever::ThreadLaunch,
        crate::project::FolderFingerprint,
    )>,
    pub(crate) access: Option<&'a super::SavedAccess>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SteerAcceptance {
    Immediate,
    AfterTurn,
    Stopped,
}

pub(crate) struct NewSteer<'a> {
    pub(crate) thread_id: &'a str,
    pub(crate) turn_number: u64,
    pub(crate) text: &'a str,
    pub(crate) shares: Option<&'a str>,
    pub(crate) images: Option<&'a str>,
    pub(crate) documents: Option<&'a str>,
    pub(crate) now: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum QueuedFolder {
    Checked(FolderFingerprint),
    Unchecked,
}

pub(crate) struct NewQueuedTurn<'a> {
    pub(crate) return_from: Option<u64>,
    pub(crate) conversation: Option<&'a super::ConversationSend>,
    pub(crate) thread_id: &'a str,
    pub(crate) catalog_folder: Option<QueuedFolder>,
    pub(crate) turn_number: u64,
    pub(crate) text: &'a str,
    pub(crate) has_quotes: bool,
    pub(crate) from_surface: bool,
    pub(crate) from_person: bool,
    pub(crate) requires_caller: bool,
    pub(crate) sent_by: Option<MessageSource>,
    pub(crate) had_shares: bool,
    pub(crate) images: Option<&'a str>,
    pub(crate) documents: Option<&'a str>,
    pub(crate) delegate: Option<&'a str>,
    pub(crate) mode: Option<&'a str>,
    pub(crate) state: QueuedState,
    pub(crate) now: i64,
}

impl Store {
    pub(super) fn create_thread(&self, id: &str, thread: &NewThread<'_>, now: i64) -> Result<(), String> {
        let (state, project, choices) = match thread.project {
            None => ("pending", None, None),
            Some(ThreadProject::NoProject) => ("chosen", None, None),
            Some(ThreadProject::Chosen(id)) => ("chosen", Some(id), None),
            Some(ThreadProject::Matched(ids)) => match ids.as_slice() {
                [] => ("matched", None, None),
                [id] => ("matched", Some(id), None),
                _ => ("matched", None, Some(ids.join(","))),
            },
        };
        self.conn
            .execute(
                "INSERT INTO threads (id, title, cwd, harness_instance, harness_name, mode, created_at, updated_at, \
                 project_state, project_id, project_choices) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10)",
                params![
                    id,
                    thread.title,
                    thread.cwd,
                    thread.harness_instance,
                    thread.harness_name,
                    thread.mode,
                    now,
                    state,
                    project,
                    choices
                ],
            )
            .map_err(|e| format!("could not create thread: {e}"))?;
        Ok(())
    }

    pub(in crate::store) fn save_access(&self, thread: &str, access: &SavedAccess) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET mode_named = ?1, baseline = ?2, \
                 baseline_instance = CASE WHEN ?2 IS NOT NULL THEN harness_instance END WHERE id = ?3",
                params![access.named, access.baseline, thread],
            )
            .map(|_| ())
            .map_err(|e| format!("could not save what a thread's access follows: {e}"))
    }

    pub(crate) fn draft_settled(&self, key: &str) -> Result<bool, String> {
        self.conn
            .query_row("SELECT EXISTS (SELECT 1 FROM draft_sends WHERE key=?1)", [key], |r| {
                r.get(0)
            })
            .map_err(|e| format!("could not read the draft receipt: {e}"))
    }

    pub(crate) fn resolve_draft(&self, key: &str) -> Result<DraftReceipt, String> {
        self.conn
            .query_row(
                "INSERT INTO draft_sends(key) VALUES(?1)
                 ON CONFLICT(key) DO UPDATE SET key=excluded.key RETURNING thread_id,conversation IS NOT NULL AND NOT withdrawn",
                [key],
                |row| {
                    Ok(match row.get(0)? {
                        Some(thread) => DraftReceipt::Sent(thread),
                        None if row.get(1)? => DraftReceipt::Retired,
                        None => DraftReceipt::Unsent,
                    })
                },
            )
            .map_err(|e| format!("could not settle the draft send: {e}"))
    }

    fn choose_turn_mode(&self, thread: &str, mode: &str, from_person: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET mode=?1, pending_mode_tightened=0,
                 mode_named=mode_named AND mode IS ?1 OR ?3 AND baseline_instance IS NOT harness_instance,
                 access_config=CASE WHEN harness_instance<>session_instance THEN access_config END WHERE id=?2",
                params![mode, thread, from_person],
            )
            .map_err(|e| format!("could not set thread mode: {e}"))?;
        if from_person {
            self.independent_access_choice(thread, mode)?;
        }
        self.forget_side_choice(thread)
    }

    /// Begins a turn with the person's message, in a new thread when
    /// `new_thread` is given. The turn, and the thread from it on, is in
    /// `mode` when one is given. All of it is saved or none of it: a thread is
    /// never left with a turn that is working in the record and that Lever
    /// never began.
    pub fn begin_turn(
        &self,
        thread_id: &str,
        new_thread: Option<NewThread<'_>>,
        message: &str,
        mode: Option<&str>,
        now: i64,
    ) -> Result<u64, String> {
        let all = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("could not begin a turn: {e}"))?;
        if let Some(thread) = new_thread {
            self.create_thread(thread_id, &thread, now)?;
        }
        if let Some(mode) = mode {
            self.choose_turn_mode(thread_id, mode, true)?;
        }
        let turn = self.create_turn(thread_id, message, None, now)?;
        self.person_wrote(thread_id, turn, None)?;
        self.release_stopped_inputs(thread_id)?;
        all.commit().map_err(|e| format!("could not begin a turn: {e}"))?;
        Ok(turn)
    }

    fn take_retry_wait(
        &self,
        thread: &str,
        wait: &WaitRecord,
        turn: Option<u64>,
        now: i64,
    ) -> Result<(), BeginTurnError> {
        self.check_goal_wake(thread, GoalWake::Wait(&wait.id))?;
        let after_stop = self
            .conn
            .query_row(
                "DELETE FROM waits WHERE id=?1 AND thread_id=?2 AND pending=?3 AND spec=?4 AND held IS NULL
                AND kind='time' AND repeat=0 AND next_at<=?5 AND retry_after_stop IS NOT NULL
                AND EXISTS (SELECT 1 FROM threads WHERE id=?2 AND archived=0 AND (waits_stopped=0 OR waits.retry_after_stop=1))
                AND (SELECT max(turn_number) FROM turns WHERE thread_id=?2)=?6
                AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=?2 AND state='working')
                RETURNING retry_after_stop",
                params![
                    wait.id,
                    thread,
                    wait.pending,
                    wait.spec,
                    now,
                    turn.map(|value| value as i64)
                ],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .map_err(|error| format!("Could not take the scheduled retry. {error}"))?
            .ok_or(BeginTurnError::RetryChanged)?;
        if after_stop {
            self.conn
                .execute("UPDATE threads SET waits_stopped=0 WHERE id=?1", [thread])
                .map_err(|error| format!("Could not resume the thread for the scheduled retry. {error}"))?;
        }
        Ok(())
    }

    pub(crate) fn keep_turn_private(&self, thread: &str, turn: u64) -> Result<(), String> {
        match self.conn.execute(
            "UPDATE turns SET private_activity=1 WHERE thread_id=?1 AND turn_number=?2",
            params![thread, turn as i64],
        ) {
            Ok(1) => Ok(()),
            _ => Err("Lever could not keep this turn private. No action was taken.".into()),
        }
    }

    /// Atomically begins a turn together with its serialized image and document
    /// attachment metadata in a single SQLite transaction.
    pub(crate) fn begin_turn_with_attachments(
        &self,
        thread_id: &str,
        new_thread: Option<NewThread<'_>>,
        message: &str,
        mode: Option<&str>,
        attachments: TurnAttachments<'_>,
        now: i64,
    ) -> Result<u64, BeginTurnError> {
        let all = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("could not begin a turn: {e}"))?;
        if let Some(wait) = attachments.retry_wait {
            self.take_retry_wait(thread_id, wait, attachments.retried_turn, now)?;
        }
        let input_assignment = if let Some(id) = attachments.queued_id {
            let assignment = self.parked_assignment(thread_id, Some(id), None)?;
            if !self.move_queued(thread_id, id, &QueuedState::Queued, &QueuedState::Going)? {
                return Err(BeginTurnError::Storage(
                    "The queued message is no longer waiting.".into(),
                ));
            }
            assignment
        } else if let Some(source) = attachments.retried_turn {
            self.input_assignment(thread_id, source)?
        } else {
            None
        };
        if let Some(ref thread) = new_thread {
            self.create_thread(thread_id, thread, now)?;
        }
        if let Some(access) = attachments.access {
            self.save_access(thread_id, access)?;
        }
        if let Some((receipt, folder)) = attachments.copy {
            self.claim_copy(receipt, folder)
                .map_err(|error| error.message().to_owned())?;
        } else if let Some(thread) = &new_thread
            && let Some(folder) = attachments.catalog_folder
            && let Ok(Some((id, _))) = self.copy_id_in_path(thread.cwd)
        {
            self.share_copy_folder(thread_id, thread.cwd, &id, folder)
                .map_err(|e| format!("could not save the working folder: {e}"))?;
        }
        if let Some(mode) = mode {
            self.choose_turn_mode(thread_id, mode, attachments.from_person)?;
        }
        let turn = self.create_turn(thread_id, message, attachments.origin.cloned(), now)?;
        if let Some(assignment) = input_assignment {
            self.bind_input_turn(thread_id, turn, assignment)?;
        }
        if attachments.private_activity {
            self.keep_turn_private(thread_id, turn)?;
        }
        if attachments.has_quotes {
            self.mark_turn_quotes(thread_id, turn)?;
        }
        if attachments.from_person {
            self.person_wrote(thread_id, turn, attachments.retried_turn)?;
            if attachments.queued_id.is_some() && attachments.origin.is_none() {
                self.save_wait_origin(thread_id, turn, turn)?;
            }
            if attachments.queued_id.is_none() && attachments.retry_wait.is_none() {
                self.release_stopped_inputs(thread_id)?;
            }
        }
        self.save_message_sender(
            thread_id,
            turn,
            attachments.sent_by,
            attachments.queued_id,
            attachments.retried_turn,
        )?;
        if let Some(linked) = attachments.linked {
            self.accept_linked_message(linked, thread_id, turn)?;
        }
        if let Some(send) = attachments.conversation {
            self.accept_conversation(send, thread_id, new_thread.is_some(), None)?;
        } else if let Some(key) = attachments.draft_key {
            self.conn
                .execute(
                    "INSERT INTO draft_sends(key,thread_id) VALUES(?1,?2)",
                    params![key, thread_id],
                )
                .map_err(|e| format!("could not save the draft receipt: {e}"))?;
        }
        self.bind_message_goal(
            thread_id,
            turn,
            attachments.conversation.and_then(|send| send.goal.as_deref()),
            attachments.queued_id,
            attachments.retried_turn,
        )?;
        if let Some(images) = attachments.images {
            self.set_turn_images(thread_id, turn, images)?;
        }
        if let Some(documents) = attachments.documents {
            self.set_turn_documents(thread_id, turn, documents)?;
        }
        if let Some(delegate) = attachments.delegate {
            self.set_turn_delegate(thread_id, turn, delegate)?;
        }
        all.commit().map_err(|e| format!("could not begin a turn: {e}"))?;
        Ok(turn)
    }

    /// Begins a turn the harness began itself, with no message from the
    /// person: what it says after a turn of the thread ended is kept apart
    /// from that turn.
    pub fn begin_harness_turn(&self, thread_id: &str, message: &str, now: i64) -> Result<u64, String> {
        let source = self.latest_turn(thread_id)?.map(|(turn, _, _)| turn);
        self.begin_harness_turn_from(
            thread_id,
            message,
            HarnessTurnContext {
                source: source.map(TurnContextSource::Session),
                ..Default::default()
            },
            now,
        )
    }

    pub(crate) fn begin_harness_turn_from(
        &self,
        thread_id: &str,
        message: &str,
        context: HarnessTurnContext<'_>,
        now: i64,
    ) -> Result<u64, String> {
        self.all_or_none("begin a turn", || {
            let turn = self.create_turn_in_mode(thread_id, message, Some(TurnOrigin::Harness), context.mode, now)?;
            if context.stopping {
                self.mark_turn_stopping(thread_id, turn)?;
            }
            if let Some(prompt) = context.waiting {
                let changed = self
                    .conn
                    .execute(
                        "UPDATE turns SET resume_after=?3 WHERE thread_id=?1 AND turn_number=?2
                           AND state='working'",
                        params![thread_id, prompt as i64, turn as i64],
                    )
                    .map_err(|e| format!("could not record the waiting turn: {e}"))?;
                if changed != 1 {
                    return Err("The waiting message is no longer active.".into());
                }
            }
            if let Some(source) = context.source {
                self.inherit_turn_context(thread_id, turn, source)?;
            }
            Ok(turn)
        })
    }

    pub(crate) fn begin_idle_compaction(
        &self,
        thread_id: &str,
        session: &str,
        message: &str,
        now: i64,
    ) -> Result<Option<u64>, String> {
        self.all_or_none("begin idle compaction", || {
            let inserted = self
                .conn
                .execute(
                    "INSERT INTO idle_compactions (thread_id, session_store, session_id)
                 SELECT id, COALESCE(session_continuation_key, session_instance), harness_session_id
                 FROM threads WHERE id = ?1 AND harness_session_id = ?2
                 ON CONFLICT DO NOTHING",
                    params![thread_id, session],
                )
                .map_err(|e| format!("could not record idle compaction: {e}"))?;
            if inserted == 0 {
                return Ok(None);
            }
            self.create_turn(thread_id, message, Some(TurnOrigin::Harness), now)
                .map(Some)
        })
    }

    pub(crate) fn rearm_idle_compaction(&self, thread_id: &str, session: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM idle_compactions WHERE thread_id = ?1 AND session_id = ?2
             AND session_store = (SELECT COALESCE(session_continuation_key, session_instance)
             FROM threads WHERE id = ?1 AND harness_session_id = ?2)",
                params![thread_id, session],
            )
            .map(|_| ())
            .map_err(|e| format!("could not rearm idle compaction: {e}"))
    }

    /// Makes a turn the harness began, and Lever ended as done when the
    /// harness went quiet, work again, when it is the thread's newest. Says
    /// whether it did.
    pub fn reopen_harness_turn(&self, thread_id: &str, turn_number: u64, now: i64) -> Result<bool, String> {
        self.all_or_none("reopen the turn", || {
            self.reopen_harness_turn_unguarded(thread_id, turn_number, now)
        })
    }

    fn reopen_harness_turn_unguarded(&self, thread_id: &str, turn_number: u64, now: i64) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "UPDATE turns SET state = 'working', ended_at = NULL \
                 WHERE thread_id = ?1 AND turn_number = ?2 AND origin = 'harness' AND message = '' AND state = 'done' \
                 AND turn_number = (SELECT turn_number FROM thread_activity WHERE thread_id = ?1)",
                params![thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not reopen the turn: {e}"))?;
        if changed > 0 {
            self.touch_thread(thread_id, now)?;
        }
        Ok(changed > 0)
    }

    /// The state of a thread turn, if it exists.
    pub fn turn_state(&self, thread_id: &str, turn: u64) -> Result<Option<TurnState>, String> {
        self.conn
            .query_row(
                "SELECT state FROM turns WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn as i64],
                |r| Ok(TurnState::from(r.get::<_, String>(0)?)),
            )
            .optional()
            .map_err(|e| format!("could not query turn state: {e}"))
    }

    /// The current turn, including a prompt that continues after a report with a higher number.
    pub fn latest_turn(&self, thread_id: &str) -> Result<Option<(u64, TurnState, Option<TurnOrigin>)>, String> {
        self.conn
            .query_row(
                "SELECT turn_number, state, origin FROM turns WHERE thread_id = ?1 \
                 AND turn_number = (SELECT turn_number FROM thread_activity WHERE thread_id = ?1)",
                params![thread_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        TurnState::from(r.get::<_, String>(1)?),
                        r.get::<_, Option<String>>(2)?.map(TurnOrigin::from),
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query the newest turn: {e}"))
    }

    fn reactivate_on_message(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .execute("UPDATE threads SET finished=0 WHERE id=?1 AND finished=1", [thread_id])
            .map_err(|e| format!("Could not reactivate the thread. {e}"))?;
        Ok(())
    }

    pub(super) fn mark_turn_quotes(&self, thread: &str, turn: u64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO meta (key,value) SELECT 'turn_quotes:'||id, '1' FROM turns
                 WHERE thread_id=?1 AND turn_number=?2",
                params![thread, turn as i64],
            )
            .map_err(|e| format!("could not mark quotes in the message: {e}"))?;
        Ok(())
    }

    pub(crate) fn turn_has_quotes(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM turns t JOIN meta m ON m.key='turn_quotes:'||t.id
                 WHERE t.thread_id=?1 AND t.turn_number=?2)",
                params![thread, turn as i64],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not check the message for quotes: {e}"))
    }

    pub(super) fn create_turn(
        &self,
        thread_id: &str,
        message: &str,
        origin: Option<TurnOrigin>,
        now: i64,
    ) -> Result<u64, String> {
        self.create_turn_in_mode(thread_id, message, origin, None, now)
    }

    fn create_turn_in_mode(
        &self,
        thread_id: &str,
        message: &str,
        origin: Option<TurnOrigin>,
        mode: Option<&str>,
        now: i64,
    ) -> Result<u64, String> {
        let next: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(turn_number), 0) + 1 FROM turns WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute next turn number: {e}"))?;
        self.conn
            .execute(
                "INSERT INTO turns (thread_id, turn_number, message, answer, state, mode, created_at, origin) \
                 VALUES (?1, ?2, ?3, '', 'working', coalesce(?6, (SELECT mode FROM threads WHERE id = ?1)), ?4, ?5)",
                params![
                    thread_id,
                    next,
                    message,
                    now,
                    origin.as_ref().map(TurnOrigin::as_str),
                    mode
                ],
            )
            .map_err(|e| format!("could not insert turn: {e}"))?;
        if origin.is_none() {
            self.reactivate_on_message(thread_id)?;
        }
        self.conn
            .execute(
                "UPDATE threads SET session_instance = harness_instance \
                 WHERE id = ?1 AND session_instance IS NULL",
                params![thread_id],
            )
            .map_err(|e| format!("could not initialize thread session instance: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(next as u64)
    }

    pub(super) fn person_wrote(&self, thread_id: &str, turn: u64, retried: Option<u64>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET from_person=1 WHERE thread_id=?1 AND turn_number=?2 AND (?3 IS NULL OR EXISTS (
                    SELECT 1 FROM turns r WHERE r.thread_id=?1 AND r.turn_number=?3 AND r.from_person))",
                params![thread_id, turn as i64, retried.map(|turn| turn as i64)],
            )
            .map(drop)
            .map_err(|e| format!("could not save who wrote the message: {e}"))
    }

    pub fn set_turn_shares(&self, thread_id: &str, turn_number: u64, shares: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET shares = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                params![shares, thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not save turn shares: {e}"))?;
        Ok(())
    }

    pub(crate) fn set_turn_failure(
        &self,
        thread_id: &str,
        turn_number: u64,
        failure: &TurnFailure,
    ) -> Result<(), String> {
        let failure = serde_json::to_string(failure).map_err(|e| format!("could not write the turn's failure: {e}"))?;
        self.conn
            .execute(
                "UPDATE turns SET failure = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                params![failure, thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not save the turn's failure: {e}"))?;
        Ok(())
    }

    pub(crate) fn mark_error_ours(&self, thread: &str, turn: u64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET error_is_ours=1 WHERE thread_id=?1 AND turn_number=?2",
                params![thread, turn as i64],
            )
            .map(|_| ())
            .map_err(|e| format!("could not save who worded the turn's error: {e}"))
    }

    pub(crate) fn mark_turn_incomplete(&self, thread_id: &str, turn_number: u64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET incomplete = 1 WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not mark the turn's record incomplete: {e}"))?;
        Ok(())
    }

    pub fn set_turn_images(&self, thread_id: &str, turn_number: u64, images: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET images = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                params![images, thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not save turn images: {e}"))?;
        Ok(())
    }

    pub fn set_turn_documents(&self, thread_id: &str, turn_number: u64, documents: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET documents = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                params![documents, thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not save turn documents: {e}"))?;
        Ok(())
    }

    pub fn set_turn_delegate(&self, thread_id: &str, turn_number: u64, delegate: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE turns SET delegate = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                params![delegate, thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not save turn delegate: {e}"))?;
        Ok(())
    }

    pub fn turn_delegate(&self, thread_id: &str, turn_number: u64) -> Result<Option<TurnDelegate>, String> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT delegate FROM turns WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("could not read turn delegate: {e}"))?
            .flatten();
        let Some(data) = raw else { return Ok(None) };
        let target: TurnDelegate =
            serde_json::from_str(&data).map_err(|e| format!("could not decode turn delegate: {e}"))?;
        if !target.is_valid() {
            return Err("The saved choice is invalid.".into());
        }
        Ok(Some(target))
    }

    /// Adds words to a turn's answer, and gives back what it put before
    /// them. Words that follow an act or a thought begin a paragraph of their
    /// own, so what the Agent says between them does not run together: the
    /// break is given back for who watches the thread to add as well.
    pub fn append_answer(
        &self,
        thread_id: &str,
        turn_number: u64,
        chunk: &str,
        now: i64,
    ) -> Result<&'static str, String> {
        let safe_chunk = super::strip_base64_png_payloads(chunk);
        let (id, direct, begins_anew): (i64, bool, bool) = self
            .conn
            .prepare_cached(
                "SELECT t.id, t.state<>'working' OR octet_length(t.answer)=0, CASE WHEN octet_length(t.answer)>0 AND EXISTS (
                     SELECT 1 FROM acts a WHERE a.thread_id=t.thread_id AND a.turn_number=t.turn_number
                         AND a.at=t.reply_bytes
                     UNION ALL
                     SELECT 1 FROM thoughts h WHERE h.thread_id=t.thread_id AND h.turn_number=t.turn_number
                         AND h.at=t.reply_bytes)
                 THEN substr(t.reply,-2)<>char(10,10) ELSE 0 END
                 FROM live_turns t WHERE t.thread_id=?1 AND t.turn_number=?2",
            )
            .and_then(|mut statement| {
                statement.query_row(params![thread_id, turn_number as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
            })
            .map_err(|e| format!("could not read where the answer stands: {e}"))?;
        let lead = if begins_anew && !safe_chunk.starts_with(ANSWER_BREAK) {
            ANSWER_BREAK
        } else {
            ""
        };
        if direct {
            self.conn.save_before_answer(id);
            self.all_or_none("append answer", || {
                self.conn
                    .execute(
                        "UPDATE turns SET answer=answer||?1||?2 WHERE id=?3",
                        params![lead, safe_chunk.as_ref(), id],
                    )
                    .map_err(|e| format!("could not append answer: {e}"))?;
                self.touch_thread(thread_id, now)
            })?;
        } else if lead.is_empty() {
            self.conn.gather_text(thread_id, id, "", &safe_chunk, now)?;
        } else {
            self.conn
                .gather_text(thread_id, id, "", &format!("{lead}{safe_chunk}"), now)?;
        }
        Ok(lead)
    }

    pub(crate) fn mark_turn_stopping(&self, thread: &str, turn: u64) -> Result<(), String> {
        let saved = self
            .conn
            .prepare_cached(
                "INSERT OR IGNORE INTO meta(key,value)
                 SELECT 'stopping_turn:'||id,'1' FROM turns
                 WHERE thread_id=?1 AND turn_number=?2 AND state='working'",
            )
            .and_then(|mut stmt| stmt.execute(params![thread, turn as i64]))
            .map_err(|e| format!("could not save the turn’s Stop: {e}"))?;
        if saved == 0
            && self
                .conn
                .prepare_cached(
                    "SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND state='working'
                     AND NOT EXISTS (SELECT 1 FROM stopping_turns WHERE id=turns.id)",
                )
                .and_then(|mut query| query.exists(params![thread, turn as i64]))
                .map_err(|e| format!("could not verify the turn’s Stop: {e}"))?
        {
            return Err("The turn’s Stop was not saved.".into());
        }
        Ok(())
    }

    pub fn finish_turn(
        &self,
        thread_id: &str,
        turn_number: u64,
        state: &TurnState,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        self.save_text(Some(thread_id))?;
        let safe_error = error.map(|e| super::strip_base64_png_payloads(e).into_owned());
        let saved = self
            .conn
            .execute(
                "UPDATE turns SET state = ?1, error = ?2, ended_at = ?3,
                    resume_after=CASE WHEN resume_after IS NOT NULL AND NOT EXISTS (
                        SELECT 1 FROM turns report WHERE report.thread_id=?4
                          AND report.turn_number=turns.resume_after
                          AND (report.state='working' OR (?1='stopped' AND report.state='interrupted')))
                      THEN resume_after END
                 WHERE thread_id = ?4 AND turn_number = ?5",
                params![
                    state.as_str(),
                    safe_error.as_deref(),
                    now,
                    thread_id,
                    turn_number as i64
                ],
            )
            .map_err(|e| format!("could not finish turn: {e}"))?;
        if saved == 0 && self.turn_state(thread_id, turn_number)? == Some(TurnState::Working) {
            return Err("The turn’s ending was not saved.".into());
        }
        // Only autonomous turn completions/failures mark the thread unread.
        if matches!(state, TurnState::Done | TurnState::Failed) {
            self.conn
                .execute("UPDATE threads SET unread = 1 WHERE id = ?1", params![thread_id])
                .map_err(|e| format!("could not mark the thread unread: {e}"))?;
        }
        self.touch_thread(thread_id, now)?;
        Ok(())
    }

    /// Atomically promotes a steering reservation in `queued` into a durable
    /// `steers` row so a failure never drops the reservation before recording
    /// the steer and its attachments.
    pub(crate) fn accept_queued_steer(
        &self,
        queued_id: &str,
        steer: NewSteer<'_>,
        acceptance: SteerAcceptance,
    ) -> Result<u64, String> {
        self.all_or_none("record accepted steer", || {
            let thread_id = steer.thread_id;
            let turn = steer.turn_number;
            let seq = self.insert_steer(steer)?;
            let (input, personal): (Option<i64>, bool) = self
                .conn
                .query_row(
                    "UPDATE steers SET sent_by=(SELECT sent_by FROM queued WHERE id=?1),
                         sent_input=(SELECT sent_input FROM queued WHERE id=?1),
                         sender=(SELECT sender FROM queued WHERE id=?1)
                     WHERE thread_id=?2 AND seq=?3 RETURNING sent_input,
                         EXISTS (SELECT 1 FROM queued WHERE id=?1 AND thread_id=?2 AND from_person)",
                    params![queued_id, thread_id, seq as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| format!("could not save who sent the message: {e}"))?;
            if let Some(input) = input {
                self.inherit_goal_notes(input, thread_id, turn)?;
            }
            if personal && acceptance == SteerAcceptance::AfterTurn {
                self.conn
                    .execute(
                        "INSERT OR IGNORE INTO meta(key,value)
                         SELECT 'deferred_steer:'||id,id FROM turns WHERE thread_id=?1 AND turn_number=?2",
                        params![thread_id, turn as i64],
                    )
                    .and_then(|_| {
                        self.conn.execute(
                            "INSERT OR IGNORE INTO meta(key,value)
                             SELECT 'deferred_wait:'||t.id||':'||w.seq,w.seq
                             FROM turns t JOIN waits w USING(thread_id)
                             WHERE t.thread_id=?1 AND t.turn_number=?2
                               AND (w.held IS NOT NULL OR w.retry_after_stop IS NOT NULL)",
                            params![thread_id, turn as i64],
                        )
                    })
                    .map_err(|e| format!("could not keep the person's message until the turn ends: {e}"))?;
            } else if personal && acceptance == SteerAcceptance::Immediate {
                self.conn
                    .execute(
                        "INSERT INTO meta(key,value)
                         SELECT 'personal_steer:'||id,'1' FROM turns
                         WHERE thread_id=?1 AND turn_number=?2 AND NOT from_person
                           AND EXISTS (SELECT 1 FROM tasks WHERE child_thread=?1)
                         ON CONFLICT(key) DO NOTHING",
                        params![thread_id, turn as i64],
                    )
                    .map_err(|e| format!("could not record the person's message: {e}"))?;
                self.release_stopped_inputs(thread_id)?;
            }
            self.delete_queued(queued_id)?;
            Ok(seq)
        })
    }

    pub(crate) fn has_deferred_steer(&self, thread: &str, turn: Option<u64>) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM deferred_steers WHERE thread_id=?1 AND (?2 IS NULL OR turn_number=?2)")
            .and_then(|mut query| query.exists(params![thread, turn.map(|n| n as i64)]))
            .map_err(|e| format!("could not check the pending message: {e}"))
    }

    pub(crate) fn deferred_hold_groups(&self, thread: &str) -> Result<Vec<String>, String> {
        self.conn
            .prepare_cached("SELECT DISTINCT group_id FROM deferred_group_holds WHERE thread_id=?1")
            .and_then(|mut query| query.query_map([thread], |row| row.get(0))?.collect())
            .map_err(|e| format!("could not check the held reminders: {e}"))
    }

    pub(crate) fn releasable_input_groups(&self, thread: &str) -> Result<Vec<String>, String> {
        self.conn
            .prepare_cached("SELECT DISTINCT group_id FROM releasable_inputs WHERE thread_id=?1")
            .and_then(|mut query| query.query_map([thread], |row| row.get(0))?.collect())
            .map_err(|e| format!("could not check the assignment’s inputs: {e}"))
    }

    pub(crate) fn settled_steers(&self) -> Result<Vec<String>, String> {
        let failed = |e| format!("could not check the accepted messages: {e}");
        self.conn
            .prepare_cached("SELECT DISTINCT thread_id FROM deferred_steers WHERE state NOT IN ('working','stopped')")
            .map_err(failed)?
            .query_map([], |row| row.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn turn_references(&self, thread: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT continuation_ref FROM turns WHERE thread_id=?1 AND continuation_ref IS NOT NULL")
            .map_err(|e| format!("Could not prepare turn references: {e}"))?;
        stmt.query_map([thread], |row| row.get(0))
            .and_then(Iterator::collect)
            .map_err(|e| format!("Could not read turn references: {e}"))
    }

    /// The harness's tool call IDs of a thread's recorded acts (including its
    /// subagents' acts).
    pub fn harness_call_ids(&self, thread_id: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT harness_call_id FROM acts WHERE thread_id = ?1 \
                 UNION \
                 SELECT DISTINCT harness_call_id FROM subagent_acts WHERE thread_id = ?1",
            )
            .map_err(|e| format!("could not prepare tool call ID query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], |r| r.get::<_, String>(0))
            .map_err(|e| format!("could not query tool call IDs: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read tool call ID row: {e}"))
    }

    /// Each recorded subagent session and the turn that launched its latest run.
    pub fn subagent_sessions(&self, thread_id: &str) -> Result<HashMap<String, Option<u64>>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT harness_session_id,owner_turn,max(seq)
                 FROM subagents WHERE thread_id=?1 GROUP BY harness_session_id",
            )
            .map_err(|e| format!("could not prepare subagent session ID query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?.map(|n| n as u64)))
            })
            .map_err(|e| format!("could not query subagent session IDs: {e}"))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| format!("could not read subagent session ID row: {e}"))
    }

    /// Ends non-resumable working turns and subagents as stopped when asked,
    /// interrupted otherwise, and returns the affected `(thread_id, turn_number)` pairs.
    pub fn interrupt_all_working(&self, now: i64) -> Result<Vec<(String, u64)>, String> {
        self.save_text(None)?;
        super::schema::recover_tasks(&self.conn, now)?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT thread_id, turn_number FROM turns WHERE state = 'working'
                      AND id NOT IN (SELECT turn_id FROM held_access) ORDER BY id ASC",
            )
            .map_err(|e| format!("could not prepare working turns query: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))
            .map_err(|e| format!("could not query working turns: {e}"))?;
        let mut interrupted = Vec::new();
        for row in rows {
            interrupted.push(row.map_err(|e| format!("could not read working turn row: {e}"))?);
        }
        if !interrupted.is_empty() {
            end_lost_turns(&self.conn, None, now)?;
        }
        self.conn
            .execute(
                &format!("UPDATE subagents SET state = {STATE_WHEN_LOST}, ended_at = ?1 WHERE state = 'working'"),
                params![now],
            )
            .map_err(|e| format!("could not mark working subagents interrupted: {e}"))?;
        self.conn
            .execute(
                "UPDATE compactions SET state = 'cancelled', ended_at = COALESCE(ended_at, ?1) WHERE state = 'in-progress'",
                params![now],
            )
            .map_err(|e| format!("could not cancel in-progress compactions: {e}"))?;
        Ok(interrupted)
    }

    pub(crate) fn interrupt_thread_working(&self, thread_id: &str, now: i64) -> Result<InterruptedThreadWork, String> {
        self.save_text(Some(thread_id))?;
        self.all_or_none("interrupt thread work", || {
            let mut stmt = self
                .conn
                .prepare(&format!("SELECT turn_number, {TURN_WHEN_LOST} FROM turns WHERE thread_id = ?1 AND state = 'working' ORDER BY turn_number"))
                .map_err(|e| format!("could not prepare thread working turns query: {e}"))?;
            let turns = stmt
                .query_map([thread_id], |r| Ok((r.get::<_, i64>(0)? as u64, TurnState::from(r.get::<_, String>(1)?))))
                .map_err(|e| format!("could not query thread working turns: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("could not read thread working turn row: {e}"))?;
            drop(stmt);
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT id, turn_number, title, created_at, at, seq, parent, {STATE_WHEN_LOST} FROM subagents \
                     WHERE thread_id = ?1 AND state = 'working' ORDER BY turn_number, seq"
                ))
                .map_err(|e| format!("could not prepare thread working subagents query: {e}"))?;
            let subagents = stmt
                .query_map([thread_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<i64>>(4)?.map(|at| at as u64),
                        r.get::<_, Option<i64>>(5)?.map(|seq| seq as u64),
                        r.get(6)?,
                        SubagentState::from(r.get::<_, String>(7)?),
                    ))
                })
                .map_err(|e| format!("could not query thread working subagents: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("could not read thread working subagent row: {e}"))?;
            drop(stmt);
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT turn_number, id, started_at, at, seq FROM compactions \
                     WHERE thread_id = ?1 AND state = 'in-progress' ORDER BY turn_number, seq",
                )
                .map_err(|e| format!("could not prepare thread compactions query: {e}"))?;
            let compactions = stmt
                .query_map([thread_id], |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)? as u64,
                        r.get::<_, i64>(4)? as u64,
                    ))
                })
                .map_err(|e| format!("could not query thread compactions: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("could not read thread compaction row: {e}"))?;
            drop(stmt);
            if !turns.is_empty() || !subagents.is_empty() || !compactions.is_empty() {
                end_lost_turns(&self.conn, Some(thread_id), now)?;
                self.conn
                    .execute(
                        &format!("UPDATE subagents SET state = {STATE_WHEN_LOST}, ended_at = ?1 WHERE thread_id = ?2 AND state = 'working'"),
                        params![now, thread_id],
                    )
                    .map_err(|e| format!("could not mark thread subagents interrupted: {e}"))?;
                self.conn
                    .execute(
                        "UPDATE compactions SET state = 'cancelled', ended_at = ?1 WHERE thread_id = ?2 AND state = 'in-progress'",
                        params![now, thread_id],
                    )
                    .map_err(|e| format!("could not cancel thread compactions: {e}"))?;
                self.touch_thread(thread_id, now)?;
            }
            let subagents = subagents
                .into_iter()
                .map(|(id, turn, title, started, at, seq, parent, state)| {
                    (
                        turn,
                        SubagentRecord {
                            parent,
                            controls: None,
                            id,
                            title,
                            state,
                            error: None,
                            started,
                            ended: Some(now),
                            at,
                            seq,
                            messages: Vec::new(),
                            acts: Vec::new(),
                        },
                    )
                })
                .collect();
            let compactions = compactions
                .into_iter()
                .map(|(turn, id, started, at, seq)| {
                    (
                        turn,
                        CompactionRecord {
                            id,
                            state: CompactionState::Cancelled,
                            started,
                            ended: Some(now),
                            at,
                            seq,
                        },
                    )
                })
                .collect();
            Ok(InterruptedThreadWork {
                turns,
                subagents,
                compactions,
            })
        })
    }

    /// The acts of `kind` that are not over, in the order they were made.
    pub fn unfinished_acts(&self, kind: &str) -> Result<Vec<LeftAct>, String> {
        let failed = |error: rusqlite::Error| format!("could not read the acts under way: {error}");
        let mut statement = self
            .conn
            .prepare(
                "SELECT thread_id, turn_number, harness_call_id, COALESCE(detail, '') FROM acts \
                 WHERE kind = ?1 AND state = ?2 ORDER BY rowid",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map(params![kind, ActState::Working.as_str()], |row| {
                Ok(LeftAct {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                    call_id: row.get(2)?,
                    detail: row.get(3)?,
                })
            })
            .map_err(failed)?;
        rows.collect::<Result<_, _>>().map_err(failed)
    }

    /// Inserts or updates an act and returns `(recorded_turn, ActRecord)` with
    /// Lever's own act ID.
    ///
    /// When `patch.is_new` is true (`ToolCall`), lookup is scoped to the
    /// current `(thread_id, turn_number, harness_call_id)` so a call ID reused
    /// on a later turn creates a distinct act. When `patch.is_new` is false
    /// (`ToolCallUpdate`), lookup matches the most recent act with that
    /// `harness_call_id` on the thread so post-turn updates find their act.
    pub fn upsert_act(&self, patch: &ActPatch<'_>, now: i64) -> Result<(u64, ActRecord), String> {
        self.record_act(patch, now).map(|(turn, act, _)| (turn, act))
    }

    pub(crate) fn record_act(&self, patch: &ActPatch<'_>, now: i64) -> Result<(u64, ActRecord, bool), String> {
        self.save_text(Some(patch.thread_id))?;
        let existing: Option<ExistingAct> = if patch.is_new {
            self.conn
                .query_row(
                    "SELECT id, turn_number, kind, title, state, detail, at, seq FROM acts \
                     WHERE thread_id = ?1 AND turn_number = ?2 AND harness_call_id = ?3",
                    params![patch.thread_id, patch.turn_number as i64, patch.harness_call_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get::<_, i64>(1)? as u64,
                            r.get(2)?,
                            r.get(3)?,
                            ActState::from(r.get::<_, String>(4)?),
                            r.get(5)?,
                            r.get::<_, Option<i64>>(6)?.map(|at| at as u64),
                            r.get::<_, Option<i64>>(7)?.map(|seq| seq as u64),
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("could not query act: {e}"))?
        } else {
            self.conn
                .query_row(
                    "SELECT id, turn_number, kind, title, state, detail, at, seq FROM acts \
                     WHERE thread_id = ?1 AND harness_call_id = ?2 \
                     ORDER BY seq DESC LIMIT 1",
                    params![patch.thread_id, patch.harness_call_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get::<_, i64>(1)? as u64,
                            r.get(2)?,
                            r.get(3)?,
                            ActState::from(r.get::<_, String>(4)?),
                            r.get(5)?,
                            r.get::<_, Option<i64>>(6)?.map(|at| at as u64),
                            r.get::<_, Option<i64>>(7)?.map(|seq| seq as u64),
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("could not query act: {e}"))?
        };

        let previous_check = existing
            .as_ref()
            .filter(|a| test_command(&a.2, &a.3))
            .map(|a| a.4.clone());
        let personal = super::withhold_act_detail(
            patch.kind,
            patch.title,
            existing.as_ref().map(|act| (act.2.as_str(), act.3.as_str())),
            patch.replace_detail,
        );
        let safe_detail = super::sanitize_act_detail_for_storage(patch.detail.filter(|_| !personal));
        let safe_title = patch.title.map(|t| super::strip_base64_png_payloads(t).into_owned());
        let redact_existing = personal || patch.detail.is_some_and(super::contains_base64_png_payload);
        let (recorded_turn, record) = if let Some((
            id,
            orig_turn,
            cur_kind,
            mut new_title,
            cur_state,
            cur_detail,
            at,
            seq,
        )) = existing
        {
            let mut new_kind = cur_kind;
            crate::mcp::update_act_identity(&mut new_kind, &mut new_title, patch.kind, safe_title);
            let new_state = patch.state.cloned().unwrap_or(cur_state);
            let new_detail = if patch.replace_detail || redact_existing {
                safe_detail
            } else {
                safe_detail.or(cur_detail)
            };
            self.conn
                .execute(
                    "UPDATE acts SET kind = ?1, title = ?2, state = ?3, detail = ?4, test_command=?6 WHERE id = ?5",
                    params![
                        new_kind,
                        new_title,
                        new_state.as_str(),
                        new_detail,
                        id,
                        test_command(&new_kind, &new_title)
                    ],
                )
                .map_err(|e| format!("could not update act: {e}"))?;
            let viewed_images = self.viewed_images_with_thumbnails(patch.thread_id, ActOwner::Turn, &id)?;
            (
                orig_turn,
                ActRecord {
                    generated_image: None,
                    viewed_images,
                    id,
                    kind: new_kind,
                    title: new_title,
                    state: new_state,
                    detail: new_detail,
                    at,
                    seq,
                },
            )
        } else {
            let seq = self.next_activity_seq(patch.thread_id)?;
            let id = format!("act-{}", sys::random_hex(6));
            let new_kind = patch.kind.unwrap_or("other").to_string();
            let new_title = safe_title.unwrap_or_else(|| "Act".to_string());
            let new_state = patch.state.cloned().unwrap_or(ActState::Pending);
            let new_detail = safe_detail;
            let at = self.save_answer_position(patch.thread_id, patch.turn_number)?;
            self.conn
                    .execute(
                        "INSERT INTO acts (id, thread_id, turn_number, harness_call_id, kind, title, state, detail, seq, at, test_command) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                        params![
                            id,
                            patch.thread_id,
                            patch.turn_number as i64,
                            patch.harness_call_id,
                            new_kind,
                            new_title,
                            new_state.as_str(),
                            new_detail,
                            seq,
                            at as i64,
                            test_command(&new_kind, &new_title)
                        ],
                    )
                    .map_err(|e| format!("could not insert act: {e}"))?;
            (
                patch.turn_number,
                ActRecord {
                    generated_image: None,
                    viewed_images: Vec::new(),
                    id,
                    kind: new_kind,
                    title: new_title,
                    state: new_state,
                    detail: new_detail,
                    at: Some(at),
                    seq: Some(seq as u64),
                },
            )
        };

        self.touch_thread(patch.thread_id, now)?;
        let check = test_command(&record.kind, &record.title).then_some(&record.state);
        let check_changed = previous_check.as_ref() != check;
        Ok((recorded_turn, record, check_changed))
    }

    pub(super) fn save_answer_position(&self, thread_id: &str, turn_number: u64) -> Result<u64, String> {
        self.save_text(Some(thread_id))?;
        self.conn
            .query_row(
                "SELECT reply_bytes FROM live_turns WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number as i64],
                |r| r.get::<_, i64>(0),
            )
            .map(|at| at as u64)
            .map_err(|e| format!("could not read where the answer stands: {e}"))
    }

    pub(super) fn next_activity_seq(&self, thread_id: &str) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT MAX(s) + 1 FROM ( \
                     SELECT COALESCE(MAX(seq), 0) AS s FROM acts WHERE thread_id = ?1 AND seq > 0 \
                     UNION ALL \
                     SELECT COALESCE(MAX(seq), 0) AS s FROM thoughts WHERE thread_id = ?1 AND seq > 0 \
                     UNION ALL \
                     SELECT COALESCE(MAX(seq), 0) AS s FROM compactions WHERE thread_id = ?1 AND seq > 0 \
                     UNION ALL \
                     SELECT COALESCE(MAX(seq), 0) AS s FROM subagents WHERE thread_id = ?1 AND seq > 0 \
                     UNION ALL \
                     SELECT COALESCE((SELECT t.seq FROM task_groups g JOIN tasks t ON t.group_id = g.id \
                     WHERE g.parent_thread = ?1 ORDER BY g.seq DESC, t.position DESC LIMIT 1), 0) AS s \
                     UNION ALL \
                     SELECT COALESCE(MAX(seq), 0) AS s FROM steers WHERE thread_id = ?1 AND seq > 0 \
                     UNION ALL \
                     SELECT COALESCE(MAX(activity_seq), 0) AS s FROM notes WHERE thread_id = ?1 AND activity_seq > 0 \
                 )",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute activity sequence: {e}"))
    }

    /// Resolves Lever's own `(act_id, kind, title)` for the most recent act on
    /// `turn_number` matching `(thread_id, harness_call_id)`.
    pub fn act_id_for_call(
        &self,
        thread_id: &str,
        turn_number: u64,
        harness_call_id: &str,
        active_only: bool,
    ) -> Result<Option<(String, String, String)>, String> {
        let sql = if active_only {
            "SELECT id, kind, title FROM acts WHERE thread_id = ?1 AND turn_number = ?2 AND harness_call_id = ?3 \
             AND state IN ('pending', 'working') ORDER BY seq DESC LIMIT 1"
        } else {
            "SELECT id, kind, title FROM acts WHERE thread_id = ?1 AND turn_number = ?2 AND harness_call_id = ?3 \
             ORDER BY seq DESC LIMIT 1"
        };
        self.conn
            .query_row(sql, params![thread_id, turn_number as i64, harness_call_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .map_err(|e| format!("could not look up act for output: {e}"))
    }

    /// Appends a sanitized reasoning chunk to a turn's thought block, creating
    /// one at the current answer byte offset if needed. Returns `(id, at, seq, is_new)`.
    pub fn append_thought(
        &self,
        thread_id: &str,
        turn_number: u64,
        harness_thought_id: Option<&str>,
        chunk: &str,
        now: i64,
    ) -> Result<(String, u64, u64, bool), String> {
        let safe_chunk = super::strip_base64_png_payloads(chunk);
        if let Some(hid) = harness_thought_id
            && let Some((id, at, seq, turn_id, working)) = self
                .conn
                .prepare_cached(
                    "SELECT h.id,h.at,h.seq,t.id,t.state='working' FROM thoughts h JOIN turns t USING(thread_id,turn_number)
                 WHERE h.thread_id=?1 AND h.turn_number=?2 AND h.harness_thought_id=?3",
                )
                .and_then(|mut statement| {
                    statement
                        .query_row(params![thread_id, turn_number as i64, hid], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, i64>(1)? as u64,
                                row.get::<_, i64>(2)? as u64,
                                row.get(3)?,
                                row.get::<_, bool>(4)?,
                            ))
                        })
                        .optional()
                })
                .map_err(|e| format!("could not query thought: {e}"))?
        {
            if working {
                self.conn.gather_text(thread_id, turn_id, &id, &safe_chunk, now)?;
            } else {
                self.all_or_none("append thought", || {
                    self.conn
                        .execute(
                            "UPDATE thoughts SET text=text||?1 WHERE id=?2",
                            params![safe_chunk.as_ref(), id],
                        )
                        .map_err(|e| format!("could not append thought: {e}"))?;
                    self.touch_thread(thread_id, now)
                })?;
            }
            return Ok((id, at, seq, false));
        }
        let seq = self.next_activity_seq(thread_id)?;
        let id = format!("th-{}", sys::random_hex(6));
        let at = self.save_answer_position(thread_id, turn_number)?;
        self.conn
            .execute(
                "INSERT INTO thoughts (id, thread_id, turn_number, harness_thought_id, text, seq, at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    thread_id,
                    turn_number as i64,
                    harness_thought_id,
                    safe_chunk.as_ref(),
                    seq,
                    at as i64
                ],
            )
            .map_err(|e| format!("could not insert thought: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok((id, at, seq as u64, true))
    }

    /// Inserts or updates a context compaction status record on `turn_number`.
    /// Returns `(record, changed)` so callers can avoid duplicate broadcasts
    /// when a harness confirms an already `in-progress` compaction.
    pub fn upsert_compaction(
        &self,
        thread_id: &str,
        turn_number: u64,
        harness_compaction_id: Option<&str>,
        state: &CompactionState,
        now: i64,
    ) -> Result<(CompactionRecord, bool), String> {
        let existing: Option<ExistingCompaction> = if let Some(hid) = harness_compaction_id {
            let by_id = self
                .conn
                .query_row(
                    "SELECT id, state, started_at, at, seq FROM compactions \
                     WHERE thread_id = ?1 AND turn_number = ?2 AND harness_compaction_id = ?3",
                    params![thread_id, turn_number as i64, hid],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)? as u64,
                            r.get::<_, i64>(4)? as u64,
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("could not query compaction: {e}"))?;
            if by_id.is_some() {
                by_id
            } else {
                self.conn
                    .query_row(
                        "SELECT id, state, started_at, at, seq FROM compactions \
                         WHERE thread_id = ?1 AND turn_number = ?2 AND harness_compaction_id IS NULL AND state = 'in-progress' \
                         ORDER BY seq DESC LIMIT 1",
                        params![thread_id, turn_number as i64],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get::<_, i64>(3)? as u64,
                                r.get::<_, i64>(4)? as u64,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|e| format!("could not query compaction: {e}"))?
            }
        } else {
            self.conn
                .query_row(
                    "SELECT id, state, started_at, at, seq FROM compactions \
                     WHERE thread_id = ?1 AND turn_number = ?2 AND state = 'in-progress' \
                     ORDER BY seq DESC LIMIT 1",
                    params![thread_id, turn_number as i64],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)? as u64,
                            r.get::<_, i64>(4)? as u64,
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("could not query compaction: {e}"))?
        };
        let ended = (*state != CompactionState::InProgress).then_some(now);
        let (record, changed) = if let Some((id, prev_state, started, at, seq)) = existing {
            self.conn
                .execute(
                    "UPDATE compactions SET harness_compaction_id = COALESCE(harness_compaction_id, ?1), state = ?2, ended_at = ?3 WHERE id = ?4",
                    params![harness_compaction_id, state.as_str(), ended, id],
                )
                .map_err(|e| format!("could not update compaction: {e}"))?;
            let changed = prev_state != state.as_str();
            (
                CompactionRecord {
                    id,
                    state: state.clone(),
                    started,
                    ended,
                    at,
                    seq,
                },
                changed,
            )
        } else {
            let seq = self.next_activity_seq(thread_id)?;
            let id = format!("cmp-{}", sys::random_hex(6));
            let at = self.save_answer_position(thread_id, turn_number)?;
            self.conn
                .execute(
                    "INSERT INTO compactions (id, thread_id, turn_number, harness_compaction_id, state, started_at, ended_at, seq, at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        id,
                        thread_id,
                        turn_number as i64,
                        harness_compaction_id,
                        state.as_str(),
                        now,
                        ended,
                        seq,
                        at as i64
                    ],
                )
                .map_err(|e| format!("could not insert compaction: {e}"))?;
            (
                CompactionRecord {
                    id,
                    state: state.clone(),
                    started: now,
                    ended,
                    at,
                    seq: seq as u64,
                },
                true,
            )
        };
        self.touch_thread(thread_id, now)?;
        Ok((record, changed))
    }

    /// Settles any `in-progress` compactions remaining on `turn_number` when the turn ends.
    pub fn settle_in_progress_compactions(
        &self,
        thread_id: &str,
        turn_number: u64,
        state: &CompactionState,
        now: i64,
    ) -> Result<Vec<CompactionRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, started_at, at, seq FROM compactions \
                 WHERE thread_id = ?1 AND turn_number = ?2 AND state = 'in-progress' ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not query in-progress compactions: {e}"))?;
        let rows: Vec<(String, i64, u64, u64)> = stmt
            .query_map(params![thread_id, turn_number as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)? as u64,
                ))
            })
            .map_err(|e| format!("could not read in-progress compactions: {e}"))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("could not read in-progress compaction row: {e}"))?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        self.conn
            .execute(
                "UPDATE compactions SET state = ?1, ended_at = ?2 \
                 WHERE thread_id = ?3 AND turn_number = ?4 AND state = 'in-progress'",
                params![state.as_str(), now, thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not settle in-progress compactions: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(rows
            .into_iter()
            .map(|(id, started, at, seq)| CompactionRecord {
                id,
                state: state.clone(),
                started,
                ended: Some(now),
                at,
                seq,
            })
            .collect())
    }

    /// Settles any `in-progress` compactions remaining on any turn of `thread_id`.
    pub fn settle_in_progress_compactions_for_thread(
        &self,
        thread_id: &str,
        state: &CompactionState,
        now: i64,
    ) -> Result<Vec<(u64, CompactionRecord)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, started_at, at, seq FROM compactions \
                 WHERE thread_id = ?1 AND state = 'in-progress' ORDER BY turn_number ASC, seq ASC",
            )
            .map_err(|e| format!("could not query thread in-progress compactions: {e}"))?;
        let rows: Vec<ThreadCompactionRow> = stmt
            .query_map(params![thread_id], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, i64>(3)? as u64,
                    r.get::<_, i64>(4)? as u64,
                ))
            })
            .map_err(|e| format!("could not read thread in-progress compactions: {e}"))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("could not read thread in-progress compaction row: {e}"))?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        self.conn
            .execute(
                "UPDATE compactions SET state = ?1, ended_at = ?2 \
                 WHERE thread_id = ?3 AND state = 'in-progress'",
                params![state.as_str(), now, thread_id],
            )
            .map_err(|e| format!("could not settle thread in-progress compactions: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(rows
            .into_iter()
            .map(|(turn, id, started, at, seq)| {
                (
                    turn,
                    CompactionRecord {
                        id,
                        state: state.clone(),
                        started,
                        ended: Some(now),
                        at,
                        seq,
                    },
                )
            })
            .collect())
    }

    /// Keeps a message the harness took into a turn under way, at the place
    /// in the turn's answer it had come to.
    pub(crate) fn insert_steer(&self, steer: NewSteer<'_>) -> Result<u64, String> {
        let NewSteer {
            thread_id,
            turn_number,
            text,
            shares,
            images,
            documents,
            now,
        } = steer;
        self.save_text(Some(thread_id))?;
        let seq = self.next_activity_seq(thread_id)?;
        let kept = self
            .conn
            .execute(
                "INSERT INTO steers (thread_id, turn_number, text, shares, images, documents, at, seq, created_at) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, reply_bytes, ?7, ?8 FROM live_turns \
                 WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number as i64, text, shares, images, documents, seq, now],
            )
            .map_err(|e| format!("could not insert steered message: {e}"))?;
        if kept == 0 {
            return Err(format!("could not insert steered message: no turn {turn_number}"));
        }
        self.reactivate_on_message(thread_id)?;
        self.touch_thread(thread_id, now)?;
        Ok(seq as u64)
    }

    /// Keeps a message that waits behind turn `turn_number` of a thread, and
    /// gives it Lever's ID. One in `state` `steering` is a message steered
    /// into the turn whose place in the queue is kept until the harness says
    /// whether it took it: the thread shows it, and it does not go.
    pub(crate) fn insert_queued(&self, queued: NewQueuedTurn<'_>) -> Result<QueuedRecord, String> {
        let NewQueuedTurn {
            return_from,
            conversation,
            thread_id,
            catalog_folder,
            turn_number,
            text,
            has_quotes,
            from_surface,
            from_person,
            requires_caller,
            sent_by,
            had_shares,
            images,
            documents,
            delegate,
            mode,
            state,
            now,
        } = queued;
        let id = format!("q-{}", sys::random_hex(6));
        let sender = sent_by
            .map(|source| self.sender_for_turn_id(source.turn_id))
            .transpose()?
            .flatten();
        let sender_json = sender
            .as_ref()
            .map(|sender| serde_json::to_string(sender).map_err(|_| "could not encode message sender"))
            .transpose()?;
        self.all_or_none("queue the message", || {
            if let Some(input) = sent_by.and_then(|source| source.input) {
                self.check_message_notes(thread_id, input)?;
            }
            if let Some(send) = conversation {
                self.accept_conversation(send, thread_id, false, Some(&id))?;
            }
            self.conn
                .execute(
                    "INSERT INTO queued (id, thread_id, turn_number, text, from_surface, had_shares, images, documents, delegate, state, created_at, from_person, requires_caller, sent_by, sender, mode, goal, goal_revision, goal_mode, goal_instance, sent_input, return_from)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                        CASE WHEN ?17 IS NOT NULL THEN (SELECT mode FROM threads WHERE id=?2) END,
                        CASE WHEN ?17 IS NOT NULL THEN (SELECT harness_instance FROM threads WHERE id=?2) END,?19,?20)",
                    params![
                        id,
                        thread_id,
                        turn_number as i64,
                        text,
                        i64::from(from_surface),
                        i64::from(had_shares),
                        images,
                        documents,
                        delegate,
                        state.as_str(),
                        now,
                        from_person,
                        requires_caller,
                        sent_by.map(|source| source.turn_id),
                        sender_json,
                        mode,
                        conversation.and_then(|send| send.goal.as_ref()).map(|work| &work.goal),
                        conversation.and_then(|send| send.goal.as_ref()).map(|work| work.expected_revision as i64),
                        sent_by.and_then(|source| source.input).map(|input| input.0),
                        return_from.map(|turn| turn as i64),
                    ],
                )
                .map_err(|e| format!("could not queue the message: {e}"))?;
            if let Some(source) = return_from {
                self.bind_queued_goal(thread_id, source, &id)?;
            } else if from_person && conversation.is_none() && self.working_goal_assignment(thread_id, turn_number)? {
                self.bind_queued_goal(thread_id, turn_number, &id)?;
            }
            if state == QueuedState::Queued {
                self.reactivate_on_message(thread_id)?;
                if from_person {
                    self.release_stopped_inputs(thread_id)?;
                }
            }
            if has_quotes {
                self.conn
                    .execute("INSERT INTO meta (key,value) VALUES ('queued_quotes:'||?1,'1')", [&id])
                    .map_err(|e| format!("could not mark quotes in the queued message: {e}"))?;
            }
            if let Some(folder) = catalog_folder {
                let value = serde_json::to_string(&folder).map_err(|_| "could not encode the queued folder")?;
                self.conn
                    .execute("INSERT INTO meta (key, value) VALUES ('queued_folder:' || ?1, ?2)", params![id, value])
                    .map_err(|e| format!("could not save the queued folder: {e}"))?;
            }
            self.touch_thread(thread_id, now)
        })?;
        Ok(QueuedRecord {
            id,
            text: text.to_string(),
            has_quotes,
            from_surface,
            from_person,
            requires_caller,
            had_shares,
            state,
            images: images.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default(),
            documents: documents.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default(),
            delegate: delegate.and_then(|s| serde_json::from_str(s).ok()),
            sender,
            mode: mode.map(str::to_owned),
        })
    }

    fn check_message_notes(&self, thread: &str, input: NoteInput) -> Result<(), String> {
        if !self.message_notes_visible(thread, input, &[])? {
            return Err("A project note used for this message changed or is unavailable.".into());
        }
        Ok(())
    }

    pub(super) fn save_message_sender(
        &self,
        thread: &str,
        turn: u64,
        sent_by: Option<MessageSource>,
        queued: Option<&str>,
        retry: Option<u64>,
    ) -> Result<(), String> {
        if sent_by.is_none() && queued.is_none() && retry.is_none() {
            return Ok(());
        }
        let sender = if queued.is_none() && retry.is_none() {
            sent_by
                .map(|source| self.sender_for_turn_id(source.turn_id))
                .transpose()?
                .flatten()
        } else {
            None
        };
        let snapshot = sender
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| "could not encode message sender")?;
        let (input, source): (Option<i64>, Option<i64>) = self
            .conn
            .query_row(
                "UPDATE turns SET sent_by=coalesce(?1,(SELECT sent_by FROM queued WHERE id=?2)),
                sent_input=coalesce(?7,(SELECT sent_input FROM queued WHERE id=?2)),
                sender=coalesce(?3,(SELECT sender FROM queued WHERE id=?2),
                    (SELECT sender FROM turns WHERE thread_id=?4 AND turn_number=?6))
             WHERE thread_id=?4 AND turn_number=?5 RETURNING sent_input,
                coalesce((SELECT return_from FROM queued WHERE id=?2 AND thread_id=?4),?6)",
                params![
                    sent_by.map(|source| source.turn_id),
                    queued,
                    snapshot,
                    thread,
                    turn as i64,
                    retry.map(|n| n as i64),
                    sent_by.and_then(|source| source.input).map(|input| input.0)
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| format!("could not save who sent the message: {e}"))?;
        if let Some(source) = source {
            let assigned = self.input_assignment(thread, turn)?.is_some();
            self.inherit_wait_origin(thread, turn, source as u64, assigned)?;
        }
        if let Some(input) = input {
            self.check_message_notes(thread, NoteInput(input))?;
            self.inherit_goal_notes(input, thread, turn)?;
        }
        Ok(())
    }

    pub(crate) fn message_sender(&self, thread: &str, turn: u64) -> Result<Option<MessageSender>, String> {
        self.conn
            .query_row(
                "SELECT sender FROM turns WHERE thread_id=?1 AND turn_number=?2",
                params![thread, turn as i64],
                |r| Self::read_sender(r, 0),
            )
            .map_err(|e| format!("could not read message sender: {e}"))
    }

    pub(super) fn read_sender(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<MessageSender>> {
        row.get::<_, Option<String>>(index)?
            .map(|raw| {
                serde_json::from_str(&raw).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(err))
                })
            })
            .transpose()
    }

    fn sender_for_turn_id(&self, id: i64) -> Result<Option<MessageSender>, String> {
        self.conn
            .query_row(
                "SELECT t.thread_id, th.title, t.turn_number
                 FROM turns t JOIN threads th ON th.id=t.thread_id WHERE t.id=?1",
                [id],
                |row| {
                    Ok(MessageSender {
                        thread: row.get(0)?,
                        title: MessageSender::title_line(&row.get::<_, String>(1)?),
                        turn: row.get::<_, i64>(2)? as u64,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not read message sender: {e}"))
    }

    pub(crate) fn queued_folder(&self, id: &str) -> Result<Option<QueuedFolder>, String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key='queued_folder:' || ?1", [id], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(|e| format!("could not read the queued folder: {e}"))?
            .map(|value| serde_json::from_str(&value).map_err(|_| "could not decode the queued folder".to_owned()))
            .transpose()
    }

    pub(crate) fn has_checked_queue(&self, thread_id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM queued q JOIN meta m ON m.key='queued_folder:' || q.id
                 WHERE q.thread_id=?1 AND q.state='queued' AND m.value!='null')",
                [thread_id],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the queued folders: {e}"))
    }

    pub(crate) fn queued_threads(&self) -> Result<Vec<String>, String> {
        let failed = |e| format!("could not find threads with waiting messages: {e}");
        self.conn
            .prepare("SELECT DISTINCT thread_id FROM queued WHERE state='queued'")
            .map_err(failed)?
            .query_map([], |row| row.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Waiting messages in send order. The thread record also includes those the
    /// harness has yet to answer, dropped ones and those with uncertain delivery.
    pub fn queued_of(&self, thread_id: &str, include_history: bool) -> Result<Vec<(u64, QueuedRecord)>, String> {
        self.queued_in(thread_id, include_history, 0, i64::MAX)
    }

    pub(super) fn queued_in(
        &self,
        thread_id: &str,
        include_history: bool,
        first: i64,
        last: i64,
    ) -> Result<Vec<(u64, QueuedRecord)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, text, from_surface, had_shares, state, images, documents, from_person, requires_caller, delegate, mode, sender,
                        EXISTS (SELECT 1 FROM meta WHERE key='queued_quotes:'||queued.id)
                 FROM queued WHERE thread_id = ?1 AND turn_number BETWEEN ?3 AND ?4 AND (state = 'queued' OR (?2 AND state IN ('steering','confirming','dropped','uncertain'))) ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare queued query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id, include_history, first, last], |r| {
                let raw_images: Option<String> = r.get(6)?;
                let raw_documents: Option<String> = r.get(7)?;
                let raw_delegate: Option<String> = r.get(10)?;
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    QueuedRecord {
                        id: r.get(1)?,
                        text: r.get(2)?,
                        has_quotes: r.get(13)?,
                        from_surface: r.get::<_, i64>(3)? != 0,
                        from_person: r.get(8)?,
                        requires_caller: r.get(9)?,
                        had_shares: r.get::<_, i64>(4)? != 0,
                        state: QueuedState::from(r.get::<_, String>(5)?),
                        images: raw_images
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        documents: raw_documents
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        delegate: raw_delegate.and_then(|s| serde_json::from_str(&s).ok()),
                        sender: Self::read_sender(r, 12)?,
                        mode: r.get(11)?,
                    },
                ))
            })
            .map_err(|e| format!("could not query queued messages: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("could not read queued row: {e}"))?);
        }
        Ok(out)
    }

    /// Takes a message that waits out of the record, as when it goes as its
    /// own turn or the person takes it back. Says whether one waited.
    pub fn remove_queued(&self, thread_id: &str, id: &str) -> Result<bool, String> {
        self.all_or_none("take the queued message back", || {
            if !self.move_queued(thread_id, id, &QueuedState::Queued, &QueuedState::Dropped)? {
                return Ok(false);
            }
            self.delete_queued(id)
        })
    }

    fn delete_queued(&self, id: &str) -> Result<bool, String> {
        let removed = self
            .conn
            .execute("DELETE FROM queued WHERE id = ?1", [id])
            .map_err(|e| format!("could not take the queued message out: {e}"))?;
        if removed > 0 {
            self.conn
                .execute("DELETE FROM meta WHERE key='queued_folder:' || ?1", [id])
                .map_err(|e| format!("could not forget the queued folder: {e}"))?;
        }
        Ok(removed > 0)
    }

    /// Moves a queued message from one state to another, as from `queued` to
    /// `going` while it begins its turn, and says whether it was in the first.
    pub fn set_queued_state(
        &self,
        thread_id: &str,
        id: &str,
        from: &QueuedState,
        to: &QueuedState,
    ) -> Result<bool, String> {
        self.all_or_none("change the queued message", || {
            let moved = self.move_queued(thread_id, id, from, to)?;
            if moved && *to == QueuedState::Queued {
                self.reactivate_on_message(thread_id)?;
            }
            Ok(moved)
        })
    }

    fn move_queued(&self, thread_id: &str, id: &str, from: &QueuedState, to: &QueuedState) -> Result<bool, String> {
        if *to == QueuedState::Going && self.queued_goal_access_changed(thread_id, id)? {
            return Ok(false);
        }
        let moved = self
            .conn
            .execute(
                "UPDATE queued SET state = ?4 WHERE thread_id=?1 AND id=?2 AND state=?3
                   AND (?4='dropped' OR NOT EXISTS (SELECT 1 FROM meta WHERE key='stopping_queued:'||?2))",
                params![thread_id, id, from.as_str(), to.as_str()],
            )
            .map_err(|e| format!("could not change the queued message: {e}"))?;
        Ok(moved > 0)
    }

    /// Takes a message that went as its own turn out of the record.
    pub fn forget_queued(&self, id: &str) -> Result<(), String> {
        self.all_or_none("forget the queued message", || self.delete_queued(id).map(|_| ()))
    }

    pub(crate) fn drop_stopped_group_queue(&self, thread: &str) -> Result<Vec<(u64, QueuedRecord)>, String> {
        self.all_or_none("drop the group's queued messages", || {
            let mut waiting = self.queued_of(thread, false)?;
            let dropped = super::schema::drop_stopped_messages(&self.conn, Some(thread))?;
            waiting.retain(|(_, message)| dropped.contains(&message.id));
            for (_, message) in &mut waiting {
                message.state = QueuedState::Dropped;
            }
            Ok(waiting)
        })
    }

    /// Drops what waits behind a thread's turn (or, with none, all it has
    /// waiting), as a Stop does. They stay in the record as not sent.
    pub fn drop_queued(&self, thread_id: &str, turn_number: Option<u64>) -> Result<Vec<(u64, QueuedRecord)>, String> {
        let waiting: Vec<(u64, QueuedRecord)> = self
            .queued_of(thread_id, false)?
            .into_iter()
            .filter(|(turn, _)| turn_number.is_none_or(|t| *turn == t))
            .collect();
        if !waiting.is_empty() {
            self.conn
                .execute(
                    "UPDATE queued SET state = 'dropped' WHERE thread_id=?1 AND state='queued' AND (?2 IS NULL OR turn_number=?2)",
                    params![thread_id,turn_number.map(|n| n as i64)],
                )
                .map_err(|e| format!("could not drop the queued message: {e}"))?;
        }
        Ok(waiting
            .into_iter()
            .map(|(turn, mut q)| {
                q.state = QueuedState::Dropped;
                (turn, q)
            })
            .collect())
    }

    /// Whether a thread already has a note with this text.
    pub fn has_note(&self, thread_id: &str, plain_text: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM notes WHERE thread_id = ?1 AND plain_text = ?2)",
                params![thread_id, plain_text],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not look for a note: {e}"))
    }

    /// Stores a note: a harness update's JSON in `notes.raw_json` along with
    /// its plain text rendering. Returns Lever's own note record.
    pub fn insert_note(
        &self,
        thread_id: &str,
        turn_number: u64,
        raw_json: &str,
        plain_text: &str,
        after_turn: bool,
        now: i64,
    ) -> Result<NoteRecord, String> {
        let seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM notes WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute note sequence: {e}"))?;
        let safe_raw = super::sanitize_json_str_for_storage(raw_json);
        let safe_plain = super::strip_base64_png_payloads(plain_text);
        let id = format!("note-{}", sys::random_hex(6));
        self.conn
            .execute(
                "INSERT INTO notes (id, thread_id, turn_number, raw_json, plain_text, after_turn, seq) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    thread_id,
                    turn_number as i64,
                    safe_raw.as_ref(),
                    safe_plain.as_ref(),
                    i64::from(after_turn),
                    seq
                ],
            )
            .map_err(|e| format!("could not insert note: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(NoteRecord {
            id,
            text: safe_plain.into_owned(),
            told: None,
            progress: false,
        })
    }

    /// Keeps a request that waits for the person, and gives it Lever's ID.
    pub fn insert_request(&self, request: &NewRequest<'_>, now: i64) -> Result<RequestRecord, String> {
        self.insert_waiting_request(request, now, None, None)
    }

    pub(crate) fn insert_waiting_request(
        &self,
        request: &NewRequest<'_>,
        now: i64,
        binding: Option<&str>,
        proposed_goal: Option<&str>,
    ) -> Result<RequestRecord, String> {
        self.save_text(Some(request.thread_id))?;
        let all = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("could not keep a request: {e}"))?;
        let seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM requests WHERE thread_id = ?1",
                params![request.thread_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute request sequence: {e}"))?;
        let id = format!("r-{}", sys::random_hex(6));
        let safe_title = super::strip_base64_png_payloads(request.title).into_owned();
        let safe_detail = super::sanitize_act_detail_for_storage(request.detail);
        let answers = serde_json::to_string(request.answers).map_err(|e| format!("could not encode answers: {e}"))?;
        let sanitized_questions: Vec<crowbar_protocol::lever::RequestQuestion> = request
            .questions
            .iter()
            .map(|q| crowbar_protocol::lever::RequestQuestion {
                id: q.id.clone(),
                header: q
                    .header
                    .as_deref()
                    .map(|s| super::strip_base64_png_payloads(s).into_owned()),
                prompt: super::strip_base64_png_payloads(&q.prompt).into_owned(),
                multi_select: q.multi_select,
                options: q
                    .options
                    .iter()
                    .map(|opt| crowbar_protocol::lever::RequestQuestionOption {
                        id: opt.id.clone(),
                        label: super::strip_base64_png_payloads(&opt.label).into_owned(),
                        description: opt
                            .description
                            .as_deref()
                            .map(|s| super::strip_base64_png_payloads(s).into_owned()),
                        preview: opt
                            .preview
                            .as_deref()
                            .map(|s| super::strip_base64_png_payloads(s).into_owned()),
                    })
                    .collect(),
                answer: None,
            })
            .collect();
        let questions_json = if sanitized_questions.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&sanitized_questions).map_err(|e| format!("could not encode questions: {e}"))?)
        };
        self.conn
            .execute(
                "INSERT INTO requests (id, thread_id, turn_number, act_id, subagent_id, kind, title, detail, path, answers, questions, state, seq, proposed_goal) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'waiting', ?12, ?13)",
                params![
                    id,
                    request.thread_id,
                    request.turn_number as i64,
                    request.act,
                    request.subagent,
                    request.kind,
                    safe_title,
                    safe_detail.as_deref().filter(|_| !crate::mcp::private_tool_detail(request.kind, &safe_title)),
                    request.path,
                    answers,
                    questions_json,
                    seq,
                    proposed_goal
                ],
            )
            .map_err(|e| format!("could not insert request: {e}"))?;
        if let Some(binding) = binding {
            self.conn
                .query_row(
                    "INSERT INTO meta(key,value)
                     SELECT 'held_access:'||id,?2 FROM requests WHERE id=?1 AND state='waiting' RETURNING key",
                    params![id, binding],
                    |_| Ok(()),
                )
                .map_err(|e| format!("could not keep the message: {e}"))?;
        }
        self.touch_thread(request.thread_id, now)?;
        all.commit().map_err(|e| format!("could not keep a request: {e}"))?;
        Ok(RequestRecord {
            id,
            act: request.act.map(str::to_string),
            subagent: request.subagent.map(str::to_string),
            kind: request.kind.to_string(),
            title: safe_title,
            detail: safe_detail,
            path: request.path.map(str::to_string),
            answers: request.answers.to_vec(),
            questions: sanitized_questions,
            secret: None,
            choice: None,
            note: None,
            state: RequestState::Waiting,
            answer: None,
        })
    }

    /// Ends a request that waits, as `answered` with `answer` or as
    /// `withdrawn`. `question_answers` holds what the person answered each
    /// question of the request, by question ID, and is kept with the
    /// questions. Returns its turn and record, or `None` when no request
    /// with that ID waits.
    pub fn end_request(
        &self,
        request_id: &str,
        state: &RequestState,
        answer: Option<&str>,
        question_answers: &BTreeMap<String, String>,
        now: i64,
    ) -> Result<Option<(String, u64, RequestRecord)>, String> {
        let questions = if question_answers.is_empty() {
            None
        } else {
            self.answered_questions(request_id, question_answers)?
        };
        let changed = self
            .conn
            .execute(
                "UPDATE requests SET state = ?1, answer = ?2, questions = COALESCE(?4, questions) \
                 WHERE id = ?3 AND state = 'waiting'",
                params![state.as_str(), answer, request_id, questions],
            )
            .map_err(|e| format!("could not end request: {e}"))?;
        if changed == 0 {
            let waiting = self
                .conn
                .prepare_cached("SELECT 1 FROM requests WHERE id=?1 AND state='waiting'")
                .and_then(|mut query| query.exists([request_id]))
                .map_err(|err| format!("could not check the request: {err}"))?;
            if waiting {
                return Err("The request is still waiting for its answer to be saved.".into());
            }
        }
        self.conn.request_end_pending(request_id, false);
        if changed == 0 {
            return Ok(None);
        }
        let thread_id: String = self
            .conn
            .query_row(
                "SELECT thread_id FROM requests WHERE id = ?1",
                params![request_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not query request: {e}"))?;
        self.touch_thread(&thread_id, now)?;
        let found = self
            .requests_of(&thread_id, Some(request_id))?
            .into_iter()
            .next()
            .map(|(turn, record)| (thread_id, turn, record));
        Ok(found)
    }

    fn answered_questions(
        &self,
        request_id: &str,
        question_answers: &BTreeMap<String, String>,
    ) -> Result<Option<String>, String> {
        let kept: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT questions FROM requests WHERE id = ?1 AND state = 'waiting'",
                params![request_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("could not query request questions: {e}"))?;
        let Some(mut questions) = kept
            .flatten()
            .and_then(|s| serde_json::from_str::<Vec<crowbar_protocol::lever::RequestQuestion>>(&s).ok())
            .filter(|questions| !questions.is_empty())
        else {
            return Ok(None);
        };
        answer_questions(&mut questions, question_answers);
        serde_json::to_string(&questions)
            .map(Some)
            .map_err(|e| format!("could not encode questions: {e}"))
    }

    pub(crate) fn record_search_read(
        &self,
        thread: &str,
        turn: u64,
        choice: &ThreadChoice,
    ) -> Result<RequestRecord, String> {
        let id = format!("r-{}", sys::random_hex(6));
        let chosen = serde_json::to_string(choice).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,state,seq,choice)
             SELECT ?1,?2,?3,?4,'Read a thread found by search','[]','answered',coalesce(max(seq),0)+1,?5
               FROM requests WHERE thread_id=?2",
                params![id, thread, turn as i64, crate::mcp::TOOL_READ_THREAD, chosen],
            )
            .map_err(|e| e.to_string())?;
        self.requests_of(thread, Some(&id))?
            .into_iter()
            .next()
            .map(|(_, record)| record)
            .ok_or_else(|| "Could not save the thread link.".to_owned())
    }

    pub(crate) fn set_thread_choice(&self, request_id: &str, choice: &ThreadChoice) -> Result<(), String> {
        let choice = serde_json::to_string(choice).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE requests SET choice = ?1 WHERE id = ?2 AND state = 'waiting'",
                params![choice, request_id],
            )
            .map(drop)
            .map_err(|e| format!("could not record the chosen thread: {e}"))
    }

    /// A thread's requests, oldest first, each with its turn: all of them, or
    /// the one with `request_id`.
    pub fn requests_of(&self, thread_id: &str, request_id: Option<&str>) -> Result<Vec<(u64, RequestRecord)>, String> {
        self.requests_in(thread_id, request_id, 0, i64::MAX)
    }

    pub(super) fn requests_in(
        &self,
        thread_id: &str,
        request_id: Option<&str>,
        first: i64,
        last: i64,
    ) -> Result<Vec<(u64, RequestRecord)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, act_id, subagent_id, kind, title, detail, path, answers, questions, state, answer, choice \
                 FROM requests WHERE thread_id = ?1 AND turn_number BETWEEN ?3 AND ?4 AND (?2 IS NULL OR id = ?2) ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare requests query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id, request_id, first, last], |r| {
                let answers: String = r.get(8)?;
                let questions: Option<String> = r.get(9)?;
                let choice: Option<String> = r.get(12)?;
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    RequestRecord {
                        id: r.get(1)?,
                        act: r.get(2)?,
                        subagent: r.get(3)?,
                        kind: r.get(4)?,
                        title: r.get(5)?,
                        detail: r.get(6)?,
                        path: r.get(7)?,
                        answers: serde_json::from_str(&answers).unwrap_or_default(),
                        secret: None,
                        choice: choice.and_then(|s| {
                            Some(ThreadRequest {
                                chosen: Some(serde_json::from_str(&s).ok()?),
                                ..ThreadRequest::default()
                            })
                        }),
                        note: None,
                        questions: questions
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        state: RequestState::from(r.get::<_, String>(10)?),
                        answer: r.get(11)?,
                    },
                ))
            })
            .map_err(|e| format!("could not query requests: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read request row: {e}"))
    }

    pub(crate) fn held_access(&self) -> Result<Vec<(String, u64, String)>, String> {
        self.conn
            .prepare("SELECT thread_id,turn_number,binding FROM held_access")
            .and_then(|mut query| {
                query
                    .query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64, row.get(2)?)))?
                    .collect()
            })
            .map_err(|e| format!("could not read pending access choices: {e}"))
    }

    /// Withdraws every request that waits, as when Lever stops.
    pub fn withdraw_all_waiting(&self) -> Result<(), String> {
        super::schema::withdraw_all_waiting(&self.conn)
    }

    pub(crate) fn private_delivery(
        &self,
        request: &str,
        answer: &str,
    ) -> Result<Option<(String, u64, RequestRecord)>, String> {
        let state = match answer {
            "submitted" | "delivering" | "provided" => RequestState::Answered,
            _ => RequestState::Withdrawn,
        };
        let failed = |e| format!("could not update private delivery: {e}");
        let change = self.conn.unchecked_transaction().map_err(failed)?;
        let thread: Option<String> = change
            .query_row(
                "UPDATE requests SET state=?3,answer=?4 WHERE id=?1 AND kind=?2 AND state='answered'
                 AND ((answer='submitted' AND ?4 NOT IN ('provided','submitted','uncertain'))
                   OR (answer='delivering' AND ?4 IN ('provided','submitted','uncertain','undelivered')))
                 RETURNING thread_id",
                params![request, crate::mcp::TOOL_REQUEST_SECRET, state.as_str(), answer],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        let Some(thread) = thread else {
            if change
                .query_row("SELECT request_ended(?1)", [request], |r| r.get(0))
                .map_err(failed)?
            {
                return Err("The private answer is still waiting to be saved.".into());
            }
            return Ok(None);
        };
        let (turn, receipt) = self
            .requests_of(&thread, Some(request))?
            .into_iter()
            .next()
            .ok_or("The private delivery receipt is missing.")?;
        change.commit().map_err(failed)?;
        Ok(Some((thread, turn, receipt)))
    }

    pub(crate) fn private_outcomes(&self, thread: &str) -> Result<Option<(String, String)>, String> {
        self.conn
            .prepare_cached(
                "SELECT json_group_array(json_object('request',r.id,'turn',r.turn_number,'label',r.title,'outcome',r.answer)),json_group_array(r.id)
                 FROM meta m CROSS JOIN json_each(m.value) pending CROSS JOIN requests r ON r.id=pending.value
                 WHERE m.key='private_outcomes:'||?1 AND r.thread_id=?1 HAVING count(*)>0",
            )
            .and_then(|mut query| query.query_row([thread], |row| Ok((row.get(0)?, row.get(1)?))).optional())
            .map_err(|e| format!("could not read private request outcomes: {e}"))
    }

    pub(crate) fn clear_private_outcomes(&self, thread: &str, included: &str) -> Result<(), String> {
        let failed = |e| format!("could not clear private request outcomes: {e}");
        if self
            .conn
            .execute(
                "DELETE FROM meta WHERE key='private_outcomes:'||?1 AND value=?2",
                [thread, included],
            )
            .map_err(failed)?
            == 0
        {
            self.conn
                .execute(
                    "UPDATE meta SET value=(SELECT json_group_array(pending.value) FROM json_each(meta.value) pending
                   WHERE pending.value NOT IN (SELECT value FROM json_each(?2)))
                 WHERE key='private_outcomes:'||?1",
                    [thread, included],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    pub(crate) fn begin_private_input_turn(
        &self,
        thread: &str,
        source: u64,
        message: &str,
        now: i64,
    ) -> Result<u64, String> {
        self.all_or_none("begin a private input turn", || {
            self.check_goal_turn(thread, source)?;
            let turn = self.create_turn(thread, message, Some(TurnOrigin::PrivateInput), now)?;
            self.inherit_turn_context(thread, turn, TurnContextSource::PrivateInput(source))?;
            Ok(turn)
        })
    }

    fn inherit_turn_context(&self, thread: &str, turn: u64, source: TurnContextSource) -> Result<(), String> {
        let Some(original) = source.turn() else {
            return self.save_wait_origin(thread, turn, turn);
        };
        let assigned = self.input_assignment(thread, original)?;
        if let Some(assignment) = assigned {
            self.bind_input_turn(thread, turn, assignment)?;
        }
        if matches!(
            source,
            TurnContextSource::Report(_) | TurnContextSource::PrivateInput(_)
        ) {
            self.inherit_wait_origin(thread, turn, original, assigned.is_some())?;
        }
        self.inherit_goal(thread, turn, original)
    }

    pub(super) fn save_wait_origin(&self, thread: &str, turn: u64, origin: u64) -> Result<(), String> {
        self.conn
            .query_row(
                "UPDATE turns SET wait_origin=?3 WHERE thread_id=?1 AND turn_number=?2 RETURNING id",
                params![thread, turn as i64, origin as i64],
                |_| Ok(()),
            )
            .map_err(|e| format!("could not save the scheduled turn’s origin: {e}"))
    }

    pub(super) fn inherit_wait_origin(
        &self,
        thread: &str,
        turn: u64,
        source: u64,
        assigned: bool,
    ) -> Result<(), String> {
        let from_assignment = assigned || self.input_assignment(thread, source)?.is_some();
        self.conn
            .query_row(
                "UPDATE turns SET wait_origin=(
                     SELECT CASE WHEN inherits_origin OR wait_origin IS NOT NULL THEN wait_origin
                                 WHEN ?4 OR (sent_by IS NULL AND continues IS NULL AND origin IS NULL AND from_person)
                                 THEN turn_number END
                     FROM wait_callers WHERE thread_id=?1 AND turn_number=?3)
                 WHERE thread_id=?1 AND turn_number=?2 RETURNING id",
                params![thread, turn as i64, source as i64, from_assignment],
                |_| Ok(()),
            )
            .map_err(|e| format!("could not save the turn’s origin: {e}"))
    }
}
