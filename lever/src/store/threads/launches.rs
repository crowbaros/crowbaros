use super::{
    CopyLaunch, LaunchRecord, NewThread, SavedAccess, Store, ThreadProject, ThreadState, TurnOrigin, switches_column,
};
use crate::project::actions::CopySetup;
use crate::project::{Folder, FolderFingerprint, ProjectError};
use crowbar_protocol::lever::{
    CreateProjectCopy, EarlierLaunch, LaunchThread, LaunchWorkspace, ProjectCopy, ThreadCopy, ThreadLaunch,
};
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
    pub(crate) fn copy_setup(&self, copy: &ProjectCopy) -> Result<Option<CopySetup>, ProjectError> {
        let saved: Option<String> = self.conn.query_row(
            "SELECT setup FROM project_copies WHERE project=?1 AND id=?2",
            params![copy.project, copy.id],
            |row| row.get(0),
        )?;
        saved
            .map(|text| {
                serde_json::from_str(&text)
                    .map_err(|_| ProjectError::Storage("Could not read the copy setup record.".into()))
            })
            .transpose()
    }

    pub(crate) fn save_copy_setup(
        &self,
        copy: &ProjectCopy,
        expected: Option<&CopySetup>,
        next: &CopySetup,
        launch: Option<(Option<&str>, &LaunchThread)>,
    ) -> Result<(), ProjectError> {
        let encode = |state: &CopySetup| {
            serde_json::to_string(state)
                .map_err(|_| ProjectError::Storage("Could not save the copy setup record.".into()))
        };
        let tx = self.conn.unchecked_transaction()?;
        if let Some((caller, request)) = launch
            && let Some(key) = &request.request_id
        {
            self.check_copy_reservation(&copy.id, caller)?;
            let reserved = tx.execute(
                "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy) VALUES (?1,?2,?3,?4)
                 ON CONFLICT(caller,request_id) DO UPDATE SET preparing_copy=excluded.preparing_copy
                 WHERE launch_requests.thread IS NULL AND launch_requests.preparing_copy=excluded.preparing_copy
                 AND launch_requests.digest=excluded.digest",
                params![
                    caller.unwrap_or_default(),
                    key,
                    digest(request).map_err(ProjectError::Storage)?,
                    copy.id
                ],
            )?;
            if reserved != 1 {
                return Err(ProjectError::Invalid(
                    "This request ID is already in use. Retry the original launch.".into(),
                ));
            }
        }
        let saved = tx.execute(
            "UPDATE project_copies SET setup=?1 WHERE project=?2 AND id=?3 AND setup IS ?4
             AND NOT EXISTS (SELECT 1 FROM threads WHERE copy_id=?3)",
            params![encode(next)?, copy.project, copy.id, expected.map(encode).transpose()?],
        )?;
        if saved != 1 {
            return Err(ProjectError::Invalid(
                "This copy or its setup changed. Check the copy before continuing.".into(),
            ));
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn save_launch_copy(
        &self,
        request: &CreateProjectCopy,
        copy: &ProjectCopy,
        launch: &CopyLaunch,
    ) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        if let Some(caller) = &launch.caller
            && !tx.query_row("SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)", [caller], |row| {
                row.get::<_, bool>(0)
            })?
        {
            return Err(ProjectError::Cancelled);
        }
        self.save_copy(request, copy)?;
        if let Some(key) = &launch.request.request_id {
            let saved = tx.execute(
                "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy) VALUES (?1,?2,?3,?4)
                 ON CONFLICT(caller,request_id) DO NOTHING",
                params![
                    launch.caller.as_deref().unwrap_or_default(),
                    key,
                    digest(&launch.request).map_err(ProjectError::Storage)?,
                    copy.id
                ],
            )?;
            if saved != 1 {
                return Err(ProjectError::Invalid(
                    "This request ID is already in use. Retry the original launch.".into(),
                ));
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn saved_workspace(
        &self,
        caller: Option<&str>,
        request: &LaunchThread,
    ) -> Result<Option<LaunchWorkspace>, ProjectError> {
        let Some(key) = request.request_id.as_deref() else {
            return Ok(None);
        };
        let saved = self
            .conn
            .query_row(
                "SELECT r.digest,t.id,COALESCE(r.preparing_copy,t.copy_id) FROM launch_requests r
             LEFT JOIN threads t ON t.id=r.thread WHERE r.caller=?1 AND r.request_id=?2",
                params![caller.unwrap_or_default(), key],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((expected, thread, copy)) = saved else {
            return Ok(None);
        };
        if expected != digest(request).map_err(ProjectError::Storage)? {
            return Err(ProjectError::Invalid(
                "This request ID already names a different launch. Use a new ID for new work.".into(),
            ));
        }
        if let Some(id) = copy {
            Ok(Some(LaunchWorkspace::ExistingCopy {
                id: Some(id),
                path: None,
            }))
        } else if thread.is_some() {
            Ok(Some(LaunchWorkspace::Root { folder: None }))
        } else {
            Err(ProjectError::Invalid(
                "That launch is no longer available here. No new thread was started.".into(),
            ))
        }
    }

    pub(crate) fn earlier_launch(&self, project: &str, id: &str) -> Result<Option<EarlierLaunch>, ProjectError> {
        let (copied, sent) = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_copies WHERE project=?1 AND request_key=?2),
                    EXISTS(SELECT 1 FROM launch_requests WHERE caller='' AND request_id=?2)",
            params![project, id],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )?;
        Ok(if copied {
            Some(EarlierLaunch::Copy)
        } else {
            sent.then_some(EarlierLaunch::Sent)
        })
    }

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
                "SELECT coalesce(s.folder_fingerprint,l.folder_fingerprint,f.folder_fingerprint),l.receipt,t.project_id,
                    coalesce(l.configured_access,0) AND NOT t.mode_named AND t.access_config IS NULL,
                    t.cwd=?2 AND (s.copy_id IS NOT NULL OR t.project_state='chosen' AND (t.project_id IS NULL OR t.copy_id IS NOT NULL OR EXISTS(
                        SELECT 1 FROM project_folders f WHERE f.project=t.project_id
                        AND f.path=t.cwd AND f.identity=l.folder_identity))),
                    coalesce(t.copy_id,s.copy_id), l.thread IS NOT NULL AND NOT EXISTS (
                        SELECT 1 FROM turns WHERE thread_id=l.thread AND state='done' AND origin IS NOT 'harness')
                        AND NOT EXISTS (SELECT 1 FROM draft_sends WHERE thread_id=l.thread),s.copy_id IS NOT NULL
             FROM threads t LEFT JOIN thread_launches l ON l.thread=t.id LEFT JOIN thread_forks f ON f.thread_id=t.id
             LEFT JOIN shared_copy_folders s ON s.thread=t.id AND s.cwd=t.cwd AND t.copy_id IS NULL
                AND (f.thread_id IS NOT NULL OR EXISTS(SELECT 1 FROM thread_sides WHERE child=t.id))
             WHERE t.id=?1 AND (l.thread IS NOT NULL OR t.copy_id IS NOT NULL OR s.copy_id IS NOT NULL)",
                params![thread, cwd],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, bool>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, bool>(6)?,
                        r.get::<_, bool>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not check the launch folder: {e}"))?;
        let Some((saved, receipt, project, configured, current, copy, first, shared)) = row else {
            return Ok(None);
        };
        if !first && copy.is_none() {
            return Ok(None);
        }
        let Some(receipt) = receipt else {
            if !current || !shared && project.is_none() {
                return Err("The thread no longer matches its copy.".into());
            }
            return Ok(Some(crate::store::LaunchFolder {
                first: false,
                saved,
                access_matches: false,
                configured_access: false,
            }));
        };
        let launch: ThreadLaunch =
            serde_json::from_str(&receipt).map_err(|_| "Could not read the launch destination.")?;
        if launch.cwd != cwd && copy.is_none() {
            return Ok(None);
        }
        if !current
            || launch.thread_id != thread
            || launch.project_id != project
            || launch.cwd != cwd
            || launch.copy.as_ref().map(|c| &c.copy_id) != copy.as_ref()
        {
            return Err("The project no longer matches the launch folder.".into());
        }
        let access_matches = first && launch.instance == instance && launch.mode == mode;
        Ok(Some(crate::store::LaunchFolder {
            first,
            saved,
            access_matches,
            configured_access: configured && access_matches,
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
        let prior = self
            .conn
            .query_row(
                "SELECT r.digest,l.receipt,t.id,first.state,l.folder_fingerprint FROM launch_requests r
             LEFT JOIN thread_launches l ON l.thread=r.thread
             LEFT JOIN threads t ON t.id=l.thread AND t.project_id IS ?3 AND t.cwd=?4
                AND t.archived=0 AND t.project_state='chosen'
             LEFT JOIN turns first ON first.thread_id=t.id AND first.turn_number=1
             WHERE r.caller=?1 AND r.request_id=?2 AND r.preparing_copy IS NULL",
                params![source.unwrap_or_default(), key, project, cwd],
                |row| {
                    let held = row.get::<_, Option<_>>(4)? == Some(FolderFingerprint::checked(folders));
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?.filter(|_| held),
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
            let project = if let Some(bound) = &receipt.copy {
                let id = receipt.project_id.as_deref().ok_or("A copy needs a project.")?;
                let copy = self.managed_copy(id, &bound.copy_id).map_err(|error| error.message().to_owned())?;
                let recovering = source.is_none()
                    && launch.request.message.is_none()
                    && launch.request.request_id.is_some()
                    && matches!(launch.request.workspace, Some(LaunchWorkspace::ExistingCopy { .. }))
                    && matches!(self.copy_setup(&copy).map_err(|error| error.message().to_owned())?,
                        Some(CopySetup::Attempt { .. }));
                if !recovering {
                    self.check_copy_reservation(&copy.id, source).map_err(|error| error.message().to_owned())?;
                }
                if ThreadCopy::from(copy.as_ref()) != **bound || copy.working.path != receipt.cwd
                    || copy.working.identity != folder.identity || receipt.copy_start.as_ref() != Some(&copy.start)
                {
                    return Err("The selected copy no longer matches the launch.".into());
                }
                self.mark_copy_used(&copy).map_err(|error| error.message().to_owned())?;
                ThreadProject::Chosen(id.to_owned())
            } else {
                self.check_direct_folder(launch.folders).map_err(|error| error.message().to_owned())?;
                match &receipt.project_id {
                    Some(id) => self.chosen_project(id, Some(folder), false)
                        .map_err(|error| error.message().to_owned())?,
                    None => ThreadProject::NoProject,
                }
            };
            self.create_thread(
                thread,
                &NewThread {
                    project: Some(&project),
                    title: &receipt.title,
                    cwd: &receipt.cwd,
                    harness_instance: &receipt.instance,
                    harness_name: &receipt.harness_name,
                    mode: &receipt.mode,
                },
                now,
            )?;
            let configured = launch.configured_access.then_some(receipt.mode.as_str());
            self.save_access(thread, &SavedAccess::begun(launch.project_baseline.or(configured)))?;
            let title_by = launch
                .request
                .title
                .as_ref()
                .map(|_| if source.is_some() { "model" } else { "person" });
            self.conn
                .execute(
                    "UPDATE threads SET model=?1,effort=?2,title_by=?3,copy_id=?5,switches=?6 WHERE id=?4",
                    params![receipt.model, receipt.effort, title_by, thread, receipt.copy.as_ref().map(|c| &c.copy_id), switches_column(launch.switches)],
                )
                .map_err(|e| format!("could not record the destination: {e}"))?;
            if let Some(message) = &launch.request.message {
                let turn = self.create_turn(thread, message, source.map(|_| TurnOrigin::Launch), now)?;
                if launch.request.has_quotes {
                    self.mark_turn_quotes(thread, turn)?;
                }
                if let Some((owner, number)) = launch.source {
                    self.save_message_sender(thread, turn, self.message_source(owner, number)?, None, None)?;
                } else {
                    self.person_wrote(thread, turn, None)?;
                }
            }
            let json = serde_json::to_string(receipt).map_err(|_| "Could not record the launch receipt.")?;
            self.conn
                .execute(
                    "INSERT INTO thread_launches (thread,source,source_turn,folder_identity,folder_fingerprint,configured_access,receipt)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    params![
                        thread,
                        source,
                        turn,
                        folder.identity,
                        fingerprint,
                        launch.configured_access,
                        json
                    ],
                )
                .map_err(|e| format!("could not record the launch origin: {e}"))?;
            if let Some(linked) = launch.linked {
                self.accept_linked_message(linked, thread, 1)?;
            }
            if let Some(key) = &launch.request.request_id {
                let recorded = self.conn
                    .execute(
                        "INSERT INTO launch_requests (caller,request_id,digest,thread) VALUES (?1,?2,?3,?4)
                         ON CONFLICT(caller,request_id) DO UPDATE SET thread=excluded.thread,preparing_copy=NULL
                         WHERE launch_requests.thread IS NULL AND launch_requests.preparing_copy=?5
                         AND launch_requests.digest=excluded.digest",
                        params![source.unwrap_or_default(), key, digest(launch.request)?, thread, receipt.copy.as_ref().map(|c| &c.copy_id)],
                    )
                    .map_err(|e| format!("could not save the launch request: {e}"))?;
                if recorded != 1 {
                    return Err("That request ID is already in use.".into());
                }
            }
            if let Some(copy) = &receipt.copy {
                self.conn.execute(
                    "UPDATE launch_requests SET preparing_copy=NULL WHERE preparing_copy=?1",
                    [&copy.copy_id],
                ).map_err(|e| format!("could not close the copy reservation: {e}"))?;
            }
            Ok(())
        })
    }
}
