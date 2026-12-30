use super::{PRIVATE, ProjectError, Store, encoded, public_turn, rows, summary, value};
use crate::store::threads::idle_branch;
use crate::sys;
use crowbar_protocol::lever::{
    CHOOSE_ACCESS, FleetDestination, MovedHistory, MovedTurn, ReviewThreadMove, ThreadDeparture, ThreadTransfer,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

const CHANGED: ProjectError = ProjectError::Changed("This thread or destination changed. Review the move again.");
const TOO_LARGE: ProjectError =
    ProjectError::Refused("The conversation is too large to move. It stays on this machine.");

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn receipt_key(transfer: &ThreadTransfer) -> String {
    format!("thread_arrival:{}:{}", transfer.pairing, transfer.thread)
}

impl Store {
    pub(crate) fn departure(&self, thread: &str) -> Result<Option<ThreadDeparture>, ProjectError> {
        Ok(value(&self.conn, &format!("thread_departure:{thread}"))?)
    }

    pub(crate) fn pending_thread_moves(&self) -> rusqlite::Result<Vec<ThreadDeparture>> {
        self.conn.prepare_cached(
            "SELECT value FROM meta WHERE key GLOB 'thread_departure:*'
             AND EXISTS(SELECT 1 FROM meta delivery WHERE delivery.key='thread_delivery:'||(meta.value->>'$.review.transfer.thread'))
             ORDER BY key"
        )?.query_map([], |row| super::from_json(row, "value", &row.get::<_, String>(0)?))?.collect()
    }

    pub(crate) fn thread_move_review(
        &self,
        destination: &FleetDestination,
        id: &str,
        instance: &str,
        check: impl FnOnce(&MovedHistory) -> Result<(), ProjectError>,
    ) -> Result<(ReviewThreadMove, String), ProjectError> {
        let sql = format!(
            "{} WHERE t.id=?1 AND NOT t.archived AND NOT ({PRIVATE}) AND t.copy_id IS NULL
                AND NOT EXISTS(SELECT 1 FROM project_goals WHERE thread=t.id)
                AND NOT EXISTS(SELECT 1 FROM waits WHERE thread_id=t.id)
                AND NOT EXISTS(SELECT 1 FROM task_groups WHERE parent_thread=t.id
                    AND delivery IN ('collecting','ready','held'))
                AND ({})",
            rows(true),
            idle_branch("root_asks"),
        );
        let row = self
            .conn
            .prepare_cached(&sql)?
            .query_row([id], summary)
            .optional()?
            .ok_or(ProjectError::Refused(
                "Choose an idle conversation outside a copy. Resolve requests, waits, goals and attached work first.",
            ))?;
        let source: String = self.conn.query_row(
            "SELECT json_array(title,cwd,project_id,project_state,harness_instance,model,mode,updated_at,
                (SELECT max(turn_number) FROM turns WHERE thread_id=?1),?2) FROM threads WHERE id=?1",
            params![id, instance],
            |r| r.get(0),
        )?;
        let mut history = MovedHistory {
            title: row.title.clone(),
            turns: Vec::new(),
        };
        let (mut withheld, mut bytes) = (0, 0);
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT {},r.message,r.answer,r.state,r.created_at,r.ended_at,
                octet_length(r.message)+octet_length(r.answer)
             FROM turns r WHERE r.thread_id=?1 ORDER BY r.turn_number",
            public_turn()
        ))?;
        let mut cursor = statement.query([id])?;
        while let Some(r) = cursor.next()? {
            if !r.get::<_, bool>(0)? {
                withheld += 1;
                continue;
            }
            bytes += r.get::<_, i64>(6)?;
            if bytes > MovedHistory::MAX_BYTES as i64 || history.turns.len() >= MovedHistory::MAX_TURNS {
                return Err(TOO_LARGE);
            }
            history.turns.push(MovedTurn {
                message: r.get(1)?,
                answer: r.get(2)?,
                state: r.get::<_, String>(3)?.into(),
                started: r.get(4)?,
                ended: r.get(5)?,
            });
        }
        if !history.valid() {
            return Err(ProjectError::Refused(
                "There are no ordinary messages to move. Private turns stay on this machine.",
            ));
        }
        check(&history)?;
        let body = encoded(&history)?;
        if body.len() > MovedHistory::MAX_BYTES {
            return Err(TOO_LARGE);
        }
        let pair = &destination.pair;
        let review = ReviewThreadMove {
            destination: destination.clone(),
            transfer: ThreadTransfer {
                source: pair.local.id.clone(),
                destination: pair.peer.id.clone(),
                pairing: pair.pairing.clone(),
                thread: id.into(),
                instance: instance.into(),
                revision: digest(body.as_bytes()),
            },
            source_revision: digest(source.as_bytes()),
            title: row.title,
            project: row.project,
            turns: history.turns.len(),
            withheld,
        };
        Ok((review, body))
    }

    pub(crate) fn release_thread(
        &self,
        review: &ReviewThreadMove,
        check: impl FnOnce(&MovedHistory) -> Result<(), ProjectError>,
    ) -> Result<Vec<u8>, ProjectError> {
        self.with_full_sync(|| {
            let id = &review.transfer.thread;
            let tx = self.conn.unchecked_transaction()?;
            let (current, body) = self.thread_move_review(&review.destination, id, &review.transfer.instance, check)?;
            if current != *review {
                return Err(CHANGED);
            }
            let departure = ThreadDeparture {
                review: review.clone(),
                received: None,
                abandoned: false,
            };
            tx.execute(
                "INSERT INTO meta(key,value) VALUES('thread_departure:'||?1,?2),('thread_delivery:'||?1,?3)",
                params![id, encoded(&departure)?, body],
            )?;
            if tx.execute(
                "UPDATE threads SET archived=1,waits_stopped=1 WHERE id=?1 AND NOT archived",
                [id],
            )? != 1
            {
                return Err(CHANGED);
            }
            tx.execute("DELETE FROM project_conversations WHERE thread=?1", [id])?;
            tx.commit()?;
            Ok(body.into_bytes())
        })
    }

    pub(crate) fn pending_delivery(&self, review: &ReviewThreadMove) -> Result<Vec<u8>, ProjectError> {
        let id = &review.transfer.thread;
        let departure = self.departure(id)?.ok_or(CHANGED)?;
        let mut saved = departure.review;
        saved.destination.address = review.destination.address;
        if saved != *review || departure.received.is_some() || departure.abandoned {
            return Err(CHANGED);
        }
        let body: String =
            self.conn
                .query_row("SELECT value FROM meta WHERE key='thread_delivery:'||?1", [id], |r| {
                    r.get(0)
                })?;
        if digest(body.as_bytes()) != review.transfer.revision {
            return Err(CHANGED);
        }
        Ok(body.into_bytes())
    }

    pub(crate) fn confirm_departure(&self, transfer: &ThreadTransfer, received: &str) -> Result<(), ProjectError> {
        self.with_full_sync(|| {
            let tx = self.conn.unchecked_transaction()?;
            let id = &transfer.thread;
            let mut departure = self.departure(id)?.ok_or(CHANGED)?;
            if departure.abandoned
                || departure.review.transfer != *transfer
                || departure.received.as_deref().is_some_and(|thread| thread != received)
            {
                return Err(CHANGED);
            }
            departure.received = Some(received.into());
            tx.execute(
                "UPDATE meta SET value=?2 WHERE key='thread_departure:'||?1",
                params![id, encoded(&departure)?],
            )?;
            tx.execute("DELETE FROM meta WHERE key='thread_delivery:'||?1", [id])?;
            tx.commit()?;
            Ok(())
        })
    }

    pub(crate) fn thread_arrival(&self, transfer: &ThreadTransfer) -> Result<Option<String>, ProjectError> {
        let receipt: Option<(ThreadTransfer, String)> = value(&self.conn, &receipt_key(transfer))?;
        match receipt {
            Some((saved, thread)) if saved == *transfer => Ok(Some(thread)),
            Some(_) => Err(CHANGED),
            None => Ok(None),
        }
    }

    pub(crate) fn receive_thread(
        &self,
        transfer: &ThreadTransfer,
        history: &MovedHistory,
        cwd: &str,
        instance: &str,
        harness: &str,
        now: i64,
    ) -> Result<String, ProjectError> {
        self.with_full_sync(|| {
            let tx = self.conn.unchecked_transaction()?;
            let body = encoded(history)?;
            if !history.valid() || body.len() > MovedHistory::MAX_BYTES || digest(body.as_bytes()) != transfer.revision
            {
                return Err(CHANGED);
            }
            if let Some(thread) = self.thread_arrival(transfer)? {
                return Ok(thread);
            }
            let id = format!("t-{}", sys::random_hex(6));
            tx.execute(
                "INSERT INTO threads(id,title,title_by,cwd,project_state,harness_instance,harness_name,mode,
                created_at,updated_at,needs_handoff,handoff_kind)
             VALUES(?1,?2,'person',?3,'chosen',?4,?5,?6,?7,?7,1,'paired')",
                params![id, history.title, cwd, instance, harness, CHOOSE_ACCESS, now],
            )?;
            {
                let mut insert = tx.prepare(
                    "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at,from_person,incomplete)
                VALUES(?1,?2,?3,?4,?5,?6,?7,1,?5 IN ('failed','interrupted'))",
                )?;
                for (n, turn) in history.turns.iter().enumerate() {
                    insert.execute(params![
                        id,
                        n as i64 + 1,
                        turn.message,
                        turn.answer,
                        turn.state.as_str(),
                        turn.started,
                        turn.ended
                    ])?;
                }
            }
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)",
                params![receipt_key(transfer), encoded(&(transfer, &id))?],
            )?;
            tx.commit()?;
            Ok(id)
        })
    }
}
