use super::{LaunchRecord, NewThread, Store, ThreadProject, ThreadState, TurnOrigin};
use crate::project::{Folder, FolderFingerprint, ProjectError};
use crowbar_protocol::lever::{LaunchThread, ThreadLaunch};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

fn digest(request: &LaunchThread) -> Result<[u8; 32], String> {
    let bytes = serde_json::to_vec(request).map_err(|_| "Could not identify the launch request.")?;
    Ok(Sha256::digest(bytes).into())
}

impl LaunchRecord<'_> {
    pub(crate) fn reports_turn_state(source: Option<&str>, project: Option<&str>) -> bool {
        source.is_none() || project.is_some()
    }
}

impl Store {
    pub(crate) fn pending_launch_folder(
        &self,
        thread: &str,
        cwd: &str,
        instance: &str,
        mode: &str,
    ) -> Result<Option<crate::store::LaunchFolder>, String> {
        let row = self
            .conn
            .query_row(
                "SELECT l.folder_fingerprint,l.receipt,t.project_id,l.configured_access,l.project_baseline,
                    t.project_state='chosen' AND (t.project_id IS NULL OR EXISTS(
                        SELECT 1 FROM project_folders f WHERE f.project=t.project_id
                        AND f.path=t.cwd AND f.identity=l.folder_identity))
             FROM thread_launches l JOIN threads t ON t.id=l.thread WHERE l.thread=?1
             AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=l.thread AND state='done' AND origin IS NOT 'harness')",
                [thread],
                |r| {
                    Ok((
                        FolderFingerprint::from_bytes(r.get(0)?),
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not check the launch folder: {e}"))?;
        let Some((fingerprint, receipt, project, configured, baseline, current)) = row else {
            return Ok(None);
        };
        let launch: ThreadLaunch =
            serde_json::from_str(&receipt).map_err(|_| "Could not read the launch destination.")?;
        if launch.cwd != cwd {
            return Ok(None);
        }
        if !current || launch.thread_id != thread || launch.project_id != project {
            return Err("The project changed before the first message.".into());
        }
        let access_matches = launch.instance == instance && launch.mode == mode;
        Ok(Some(crate::store::LaunchFolder {
            fingerprint,
            access_matches,
            configured_access: configured && access_matches,
            project_baseline: baseline.filter(|_| access_matches),
        }))
    }

    pub(crate) fn prior_launch(
        &self,
        source: Option<&str>,
        request: &LaunchThread,
        project: Option<&str>,
        folders: &[Folder],
    ) -> Result<Option<ThreadLaunch>, ProjectError> {
        let Some(key) = request.request_id.as_deref() else {
            return Ok(None);
        };
        let cwd = &folders
            .first()
            .ok_or_else(|| ProjectError::Invalid("Check the launch folder.".into()))?
            .path;
        let fingerprint = FolderFingerprint::checked(folders);
        let prior = self
            .conn
            .query_row(
                "SELECT r.digest,l.receipt,t.id,first.state FROM launch_requests r
             LEFT JOIN thread_launches l ON l.thread=r.thread AND l.folder_fingerprint=?3
             LEFT JOIN threads t ON t.id=l.thread AND t.project_id IS ?4 AND t.cwd=?5
                AND t.archived=0 AND t.project_state='chosen'
             LEFT JOIN turns first ON first.thread_id=t.id AND first.turn_number=1
             WHERE r.caller=?1 AND r.request_id=?2",
                params![source.unwrap_or_default(), key, fingerprint.bytes(), project, cwd],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((expected, json, thread, state)) = prior else {
            return Ok(None);
        };
        if expected != digest(request).map_err(ProjectError::Storage)? {
            return Err(ProjectError::Invalid(
                "This request ID already names a different launch. Use a new ID for new work.".into(),
            ));
        }
        let receipt = json
            .as_deref()
            .and_then(|value| serde_json::from_str::<ThreadLaunch>(value).ok());
        let Some(mut receipt) = receipt.filter(|receipt| {
            Some(&receipt.thread_id) == thread.as_ref()
                && receipt.project_id.as_deref() == project
                && receipt.cwd == *cwd
        }) else {
            return Err(ProjectError::Invalid(
                "That launch is no longer available here. No new thread was started.".into(),
            ));
        };
        if receipt.turn.is_some() {
            let state = state.ok_or_else(|| ProjectError::Storage("The first turn is missing.".into()))?;
            if LaunchRecord::reports_turn_state(source, project) {
                receipt.state = ThreadState::from(state);
            }
        }
        Ok(Some(receipt))
    }

    pub(crate) fn begin_launch(&self, launch: LaunchRecord<'_>, now: i64) -> Result<(), String> {
        let receipt = launch.receipt;
        let thread = &receipt.thread_id;
        let source = launch.source.map(|(id, _)| id);
        let turn = launch.source.map(|(_, turn)| turn as i64);
        let folder = launch
            .folders
            .first()
            .filter(|folder| folder.path == receipt.cwd)
            .ok_or("Check the launch folder.")?;
        let fingerprint = FolderFingerprint::checked(launch.folders);
        self.all_or_none("launch a thread", || {
            let project = if let Some(id) = &receipt.project_id {
                self.chosen_project(id, Some(folder), false)
                    .map_err(|error| error.message().to_owned())?
            } else {
                ThreadProject::NoProject
            };
            self.create_thread(
                thread,
                &NewThread {
                    project: Some(&project),
                    title: &receipt.title,
                    cwd: &receipt.cwd,
                    harness_instance: Some(&receipt.instance),
                    harness_name: Some(&receipt.harness_name),
                    mode: &receipt.mode,
                },
                now,
            )?;
            let title_by = launch
                .request
                .title
                .as_ref()
                .map(|_| if source.is_some() { "model" } else { "person" });
            self.conn
                .execute(
                    "UPDATE threads SET model=?1,effort=?2,title_by=?3 WHERE id=?4",
                    params![receipt.model, receipt.effort, title_by, thread],
                )
                .map_err(|e| format!("could not record the destination: {e}"))?;
            if let Some(message) = &launch.request.message {
                self.create_turn(thread, message, None, source.map(|_| TurnOrigin::Launch), now)?;
            }
            let json = serde_json::to_string(receipt).map_err(|_| "Could not record the launch receipt.")?;
            self.conn
                .execute(
                    "INSERT INTO thread_launches (thread,source,source_turn,folder_identity,folder_fingerprint,configured_access,project_baseline,receipt)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        thread,
                        source,
                        turn,
                        folder.identity,
                        fingerprint.bytes(),
                        launch.configured_access,
                        launch.project_baseline,
                        json
                    ],
                )
                .map_err(|e| format!("could not record the launch origin: {e}"))?;
            if let Some(key) = &launch.request.request_id {
                self.conn
                    .execute(
                        "INSERT INTO launch_requests (caller,request_id,digest,thread) VALUES (?1,?2,?3,?4)",
                        params![source.unwrap_or_default(), key, digest(launch.request)?, thread],
                    )
                    .map_err(|e| format!("could not save the launch request: {e}"))?;
            }
            Ok(())
        })
    }
}
