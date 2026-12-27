mod goals;

use super::Store;
use crate::project::ProjectError;
use rusqlite::{OptionalExtension, params};

#[derive(Clone, Debug)]
pub(crate) struct ConversationSend {
    pub(crate) goal: Option<Box<crowbar_protocol::lever::GoalWork>>,
    pub(crate) project: String,
    pub(crate) key: Option<String>,
    pub(crate) digest: [u8; 32],
}

impl ConversationSend {
    pub(crate) fn receipt(&self) -> Option<(&str, &[u8; 32])> {
        self.key.as_deref().map(|key| (key, &self.digest))
    }
}

pub(crate) enum ConversationTarget {
    Vacant,
    Bound(String),
    Accepted(String, Option<(u64, String)>),
}

impl Store {
    pub(crate) fn conversation_target(
        &self,
        project: &str,
        receipt: Option<(&str, &[u8; 32])>,
    ) -> Result<ConversationTarget, ProjectError> {
        let (key, digest) = receipt.unzip();
        let (thread, archived, settled, matches, waiting, withdrawn) = self
            .conn
            .query_row(
                "SELECT c.thread, t.archived, d.key IS NOT NULL,
                    d.thread_id=c.thread AND d.conversation=p.id AND d.digest=?3,
                    q.turn_number, q.id, d.withdrawn AND d.conversation=p.id
             FROM projects p
             LEFT JOIN project_conversations c ON c.project=p.id
             LEFT JOIN threads t ON t.id=c.thread AND t.project_id=p.id
             LEFT JOIN draft_sends d ON d.key=?2
             LEFT JOIN queued q ON q.id=d.queued AND q.thread_id=c.thread AND q.state='queued'
             WHERE p.id=?1 AND p.visibility='visible' AND p.archive_id IS NULL",
                params![project, key, digest],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<bool>>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, Option<bool>>(3)?,
                        row.get::<_, Option<i64>>(4)?
                            .map(|n| n as u64)
                            .zip(row.get::<_, Option<String>>(5)?),
                        row.get::<_, Option<bool>>(6)?.unwrap_or(false),
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| {
                ProjectError::Invalid(
                    "This project is unavailable. Restore it or check its folder before sending.".into(),
                )
            })?;
        if withdrawn {
            return Err(ProjectError::Invalid(
                "This queued message was taken back or stopped. Use a new key to send it again.".into(),
            ));
        }
        if settled && matches != Some(true) {
            return Err(ProjectError::Invalid(
                "That message key is already settled. Check the project conversation before sending again.".into(),
            ));
        }
        match thread {
            None => Ok(ConversationTarget::Vacant),
            Some(_) if archived != Some(false) => Err(ProjectError::Invalid(
                "Restore the project conversation before sending a message.".into(),
            )),
            Some(thread) if settled => Ok(ConversationTarget::Accepted(thread, waiting)),
            Some(thread) => Ok(ConversationTarget::Bound(thread)),
        }
    }

    pub(in crate::store) fn accept_conversation(
        &self,
        send: &ConversationSend,
        thread: &str,
        first: bool,
        queued: Option<&str>,
    ) -> Result<(), String> {
        if first {
            let bound = self
                .conn
                .execute(
                    "INSERT INTO project_conversations(project,thread)
                 SELECT p.id,t.id FROM projects p JOIN threads t ON t.project_id=p.id
                 WHERE p.id=?1 AND t.id=?2 AND p.visibility='visible' AND p.archive_id IS NULL AND NOT t.archived",
                    params![send.project, thread],
                )
                .map_err(|e| format!("could not save the project conversation: {e}"))?;
            if bound != 1 {
                return Err("Check the project before starting its conversation.".into());
            }
        }
        if !matches!(self.conversation_target(&send.project, send.receipt()), Ok(ConversationTarget::Bound(id)) if id == thread)
        {
            return Err("The project conversation changed. Open the project again.".into());
        }
        if let Some(goal) = &send.goal {
            self.check_goal_work(&send.project, thread, goal)
                .map_err(|error| error.message().to_owned())?;
        }
        if let Some(key) = &send.key {
            self.conn
                .execute(
                    "INSERT INTO draft_sends(key,thread_id,conversation,digest,queued) VALUES(?1,?2,?3,?4,?5)",
                    params![key, thread, send.project, send.digest, queued],
                )
                .map_err(|e| format!("could not save the project message receipt: {e}"))?;
        }
        Ok(())
    }
}
