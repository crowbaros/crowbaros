mod history;

use super::{Store, read_switches};
use crate::project::{Folder, FolderFingerprint, ProjectError};
use crowbar_protocol::lever::{
    FleetPair, LinkedProject, LinkedThread, OwnedThread, ProjectPlace, ProjectReport, ProjectStart, ProjectVisit,
    ThreadState, TurnState,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

const VISIBLE: &str = "t.project_id=?1 AND t.cwd=?2 AND t.project_state IN ('chosen','matched')
    AND t.archived=0 AND t.copy_id IS NULL AND NOT t.needs_history
    AND NOT EXISTS (SELECT 1 FROM thread_sides WHERE child=t.id AND NOT independent)
    AND NOT EXISTS (SELECT 1 FROM tasks WHERE child_thread=t.id)
    AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.id)
    AND EXISTS (SELECT 1 FROM projects p JOIN project_folders f ON f.project=p.id
        WHERE p.id=t.project_id AND p.visibility='visible' AND p.archive_id IS NULL
        AND f.main AND f.path=t.cwd AND NOT f.missing)";

const GONE: &str = "This thread is no longer available at the selected destination.";
const CHANGED: &str = "That message key belongs to another request. Check the original before sending again.";

#[derive(Clone, Debug)]
pub(crate) struct LinkedMessage {
    operation: [u8; 32],
    digest: Option<[u8; 32]>,
    destination: [u8; 32],
    key: String,
    pub(crate) place: ProjectPlace,
    pub(crate) revision: u64,
}

impl LinkedMessage {
    pub(crate) fn new(pair: &FleetPair, place: &ProjectPlace, visit: &ProjectVisit, revision: u64) -> Option<Self> {
        let key = visit.key()?;
        let operation = Sha256::digest(serde_json::to_vec(&(&pair.local.id, &pair.peer.id, &pair.pairing, key)).ok()?);
        let digest = match visit {
            ProjectVisit::Resolve { .. } => None,
            _ => Some(Sha256::digest(serde_json::to_vec(visit).ok()?).into()),
        };
        Some(Self {
            operation: operation.into(),
            destination: Sha256::digest(serde_json::to_vec(place).ok()?).into(),
            digest,
            key: key.to_owned(),
            place: place.clone(),
            revision,
        })
    }

    pub(crate) fn matches(&self, folders: &[Folder]) -> bool {
        folders.first().is_some_and(|f| f.path == self.place.folder) && Self::identity(folders) == self.place.identity
    }

    pub(crate) fn identity(folders: &[Folder]) -> String {
        format!("{:x}", Sha256::digest(FolderFingerprint::checked(folders).0))
    }
}

impl Store {
    pub(crate) fn project_links(&self, local: Option<&str>) -> Result<Vec<LinkedProject>, ProjectError> {
        self.conn
            .prepare("SELECT link FROM project_links WHERE ?1 IS NULL OR local=?1 ORDER BY local,owner")?
            .query_map([local], |row| row.get::<_, String>(0))?
            .map(|link| {
                serde_json::from_str(&link?).map_err(|_| ProjectError::Storage("Check the saved project links.".into()))
            })
            .collect()
    }

    pub(crate) fn link_project(&self, link: &LinkedProject) -> Result<(), ProjectError> {
        if link.place.owner != link.destination.pair.peer.id
            || self.launch_project(Some(&link.local), None)?.id != link.local
        {
            return Err(ProjectError::Invalid("Check the project on each machine.".into()));
        }
        let encoded =
            serde_json::to_string(link).map_err(|_| ProjectError::Storage("Could not save this link.".into()))?;
        let changed = self.conn.execute(
            "INSERT INTO project_links(local,owner,project,link) VALUES(?1,?2,?3,?4)
             ON CONFLICT(local,owner) DO UPDATE SET link=excluded.link
             WHERE project_links.project=excluded.project
               AND json_extract(project_links.link,'$.place')=json_extract(excluded.link,'$.place')
               AND json_extract(project_links.link,'$.destination.pair')=json_extract(excluded.link,'$.destination.pair')
             ON CONFLICT(owner,project) DO NOTHING",
            params![link.local,link.place.owner.0,link.place.project,encoded],
        )?;
        if changed == 0 {
            return Err(ProjectError::Invalid(
                "These projects already have a different link. Unlink it first.".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn unlink_project(&self, link: &LinkedProject) -> Result<(), ProjectError> {
        let encoded =
            serde_json::to_string(link).map_err(|_| ProjectError::Storage("Could not read the link.".into()))?;
        if self.conn.execute(
            "DELETE FROM project_links WHERE local=?1 AND owner=?2 AND link=?3",
            params![link.local, link.place.owner.0, encoded],
        )? != 1
        {
            return Err(ProjectError::Invalid(
                "The link has changed. Check the saved links again.".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn linked_thread(&self, target: &OwnedThread) -> Result<Option<LinkedThread>, ProjectError> {
        let sql = format!(
            "SELECT t.title,t.harness_instance,t.model,t.effort,t.mode,t.switches,r.turn_number,r.state
            FROM threads t LEFT JOIN turns r ON r.thread_id=t.id AND r.turn_number=(
                SELECT max(turn_number) FROM turns WHERE thread_id=t.id)
            WHERE t.id=?3 AND {VISIBLE}"
        );
        Ok(self
            .conn
            .prepare_cached(&sql)?
            .query_row(
                params![target.place.project, target.place.folder, target.thread],
                |row| {
                    Ok(LinkedThread {
                        target: target.clone(),
                        title: row.get(0)?,
                        start: ProjectStart {
                            instance: row.get(1)?,
                            model: row.get(2)?,
                            effort: row.get(3)?,
                            mode: row.get(4)?,
                            switches: read_switches(row, "switches")?,
                        },
                        turn: row.get::<_, Option<i64>>(6)?.map(|n| n as u64),
                        state: row
                            .get::<_, Option<String>>(7)?
                            .map_or(ThreadState::Idle, ThreadState::from),
                        waiting: false,
                    })
                },
            )
            .optional()?)
    }

    pub(in crate::store) fn accept_linked_message(
        &self,
        message: &LinkedMessage,
        thread: &str,
        turn: u64,
    ) -> Result<(), String> {
        let target = OwnedThread {
            place: message.place.clone(),
            thread: thread.into(),
        };
        let current = self
            .linked_thread(&target)
            .map_err(|_| GONE)?
            .filter(|t| t.turn == Some(turn))
            .ok_or(GONE)?;
        let start = serde_json::to_string(&current.start).map_err(|_| GONE)?;
        self.conn
            .execute(
                "INSERT INTO linked_messages(operation,destination,digest,thread,turn,start) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    message.operation,
                    message.destination,
                    message.digest.ok_or(CHANGED)?,
                    thread,
                    turn as i64,
                    start
                ],
            )
            .map_err(|_| "Could not save this operation. Check its receipt before retrying.".to_owned())?;
        Ok(())
    }

    pub(crate) fn linked_receipt(&self, message: &LinkedMessage) -> Result<Option<ProjectReport>, ProjectError> {
        let saved = self
            .conn
            .query_row(
                "SELECT m.destination,m.digest,m.thread,m.turn,m.start,r.state
             FROM linked_messages m LEFT JOIN turns r ON r.thread_id=m.thread AND r.turn_number=m.turn
             WHERE m.operation=?1",
                [message.operation],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<Vec<u8>>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)? as u64,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((destination, digest, thread, turn, start, state)) = saved else {
            return Ok(None);
        };
        if destination != message.destination || message.digest.zip(digest).is_some_and(|(want, got)| got != want) {
            return Err(ProjectError::Invalid(CHANGED.into()));
        }
        let key = message.key.clone();
        let (Some(thread), Some(start), Some(state)) = (thread, start, state) else {
            return Ok(Some(ProjectReport::Retired { key }));
        };
        let target = OwnedThread {
            place: message.place.clone(),
            thread,
        };
        if self.linked_thread(&target)?.is_none() {
            return Ok(Some(ProjectReport::Retired { key }));
        }
        let start = serde_json::from_str(&start)
            .map_err(|_| ProjectError::Storage("Could not read the accepted destination.".into()))?;
        Ok(Some(ProjectReport::Accepted {
            key,
            target,
            turn,
            start,
            state: TurnState::from(state),
        }))
    }
}
