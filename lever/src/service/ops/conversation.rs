use super::{ClientRequest, ErrorCode, RequestOutcome, Service, StartRequest, Wanted, WireReply, error_outcome};
use crate::store::{ConversationSend, ConversationTarget, ThreadProject};
use crowbar_protocol::lever::{CHOOSE_ACCESS, CONFIGURED_ACCESS, LaunchWorkspace, QueuedState};
use sha2::{Digest, Sha256};

pub(super) fn check_access(request: &super::SendRequest, mode: &str) -> Result<(), RequestOutcome> {
    if request.expected_mode.as_deref().is_some_and(|shown| shown != mode) {
        return Err(error_outcome(
            ErrorCode::InvalidMode,
            "Project access changed. Check the access before sending this message again.",
        ));
    }
    Ok(())
}

fn changed() -> RequestOutcome {
    error_outcome(
        ErrorCode::ProjectChanged,
        "The project conversation changed. Open the project again and check where the message will go.",
    )
}

impl Service {
    pub(in super::super) fn resume_conversation(&self, project: &str, thread: &str) -> RequestOutcome {
        let record = self.recorded();
        match record.conversation_target(project, None) {
            Ok(ConversationTarget::Bound(id)) if id == thread && !record.being_deleted(thread) => {
                self.resume_from_store(thread)
            }
            Err(error) if error.code() == ErrorCode::StorageError => {
                super::super::wire::error_outcome_for_request(error.code(), error.message(), thread)
            }
            _ => super::super::wire::error_outcome_for_request(
                ErrorCode::NoThread,
                "The conversation is no longer available in this project. Open the project again.",
                thread,
            ),
        }
    }

    fn conversation_destination(
        &self,
        send: &ConversationSend,
        expected: Option<&str>,
        workspace: Option<&LaunchWorkspace>,
        from_surface: bool,
    ) -> Result<Option<String>, RequestOutcome> {
        let record = self.recorded();
        let target = record
            .conversation_target(&send.project, send.receipt())
            .map_err(|error| error_outcome(error.code(), error.message()))?;
        let (thread, accepted, waiting) = match target {
            ConversationTarget::Vacant if expected.is_none() => return Ok(None),
            ConversationTarget::Vacant => return Err(changed()),
            ConversationTarget::Bound(thread) => (thread, false, None),
            ConversationTarget::Accepted(thread, waiting) => (thread, true, waiting),
        };
        if expected.is_some_and(|id| id != thread) || record.being_deleted(&thread) {
            return Err(changed());
        }
        if !from_surface
            && let Some((turn, queued)) = waiting
            && !record.queue_waits_for_person(&thread)
        {
            return Err(RequestOutcome {
                reply: Some(
                    WireReply::Queued {
                        thread: thread.clone(),
                        turn,
                        queued,
                        state: QueuedState::Queued,
                    }
                    .into(),
                ),
                subscribe: Some(thread),
                ..Default::default()
            });
        }
        if accepted && let Some(key) = &send.key {
            return Err(RequestOutcome {
                reply: Some(
                    WireReply::DraftResolved {
                        retired: false,
                        key: key.clone(),
                        thread: Some(thread),
                    }
                    .into(),
                ),
                ..Default::default()
            });
        }
        if let Some(goal) = &send.goal {
            record
                .check_goal_work(&send.project, &thread, goal)
                .map_err(|error| error_outcome(error.code(), error.message()))?;
        }
        if expected.is_some()
            && let Some(workspace) = workspace
        {
            let copy = record
                .thread_copy(&thread)
                .map_err(|error| error_outcome(error.code(), error.message()))?;
            let matches = match (workspace, copy) {
                (LaunchWorkspace::Root { folder: Some(folder) }, None) => record
                    .meta(&thread)
                    .map_err(|error| error_outcome(ErrorCode::StorageError, &error))?
                    .is_some_and(|meta| meta.cwd == *folder),
                (
                    LaunchWorkspace::ExistingCopy {
                        id: Some(id),
                        path: Some(path),
                    },
                    Some(saved),
                ) => saved.id == *id && saved.working.path == *path,
                _ => false,
            };
            if !matches {
                return Err(changed());
            }
        }
        Ok(Some(thread))
    }

    pub(super) fn check_conversation(
        &self,
        request: &super::SendRequest,
        from_surface: bool,
    ) -> Result<(), RequestOutcome> {
        let Some(send) = &request.conversation else {
            return Ok(());
        };
        let thread = request.thread.as_deref();
        let destination = self.conversation_destination(send, thread, request.workspace.as_ref(), from_surface)?;
        if destination.as_deref() != thread {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn route_conversation(
        &self,
        request: &mut ClientRequest,
        from_surface: bool,
    ) -> Result<Option<ConversationSend>, RequestOutcome> {
        let ClientRequest::Send {
            goal,
            conversation: Some(id),
            draft_key,
            thread,
            project,
            cwd,
            workspace,
            expected_start,
            expected_mode,
            text,
            has_quotes,
            instance,
            mode,
            model,
            effort,
            switches,
            shares,
            images,
            documents,
            secrets,
            delegate,
            ..
        } = request
        else {
            return Ok(None);
        };
        let mut hasher = Sha256::new();
        if draft_key.is_some() {
            serde_json::to_writer(
                &mut hasher,
                &(
                    &*text,
                    &*instance,
                    &*mode,
                    &*model,
                    &*effort,
                    switches.as_ref().filter(|s| !s.is_empty()),
                    &*shares,
                    &*images,
                    &*documents,
                    &*delegate,
                ),
            )
            .map_err(|_| error_outcome(ErrorCode::InvalidRequest, "Check the message and its attachments."))?;
            if !secrets.is_empty() {
                serde_json::to_writer(&mut hasher, &secrets.keys().collect::<Vec<_>>())
                    .map_err(|_| error_outcome(ErrorCode::InvalidRequest, "Check the secret names."))?;
            }
            if *has_quotes {
                hasher.update(b"has_quotes");
            }
            if let Some(work) = goal {
                serde_json::to_writer(&mut hasher, work)
                    .map_err(|_| error_outcome(ErrorCode::InvalidRequest, "Check the goal and its revision."))?;
            }
        }
        let send = ConversationSend {
            goal: goal.clone(),
            project: id.clone(),
            key: draft_key.clone(),
            digest: hasher.finalize().into(),
        };
        let destination = self.conversation_destination(&send, thread.as_deref(), workspace.as_ref(), from_surface)?;
        if expected_mode.as_deref() == Some(CHOOSE_ACCESS) {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Choose access before sending a new message.",
            ));
        }
        if let Some(bound) = destination
            && thread.is_none()
        {
            let record = self.recorded();
            let meta = record
                .meta(&bound)
                .map_err(|error| error_outcome(ErrorCode::StorageError, &error))?
                .ok_or_else(changed)?;
            let copy = record
                .thread_copy(&bound)
                .map_err(|error| error_outcome(error.code(), error.message()))?;
            let place_matches = match (workspace.as_ref(), copy.as_deref()) {
                (Some(LaunchWorkspace::ExistingCopy { id: Some(id), path }), Some(saved)) => {
                    saved.id == *id
                        && saved.working.path == meta.cwd
                        && path.as_ref().is_none_or(|path| path == &saved.working.path)
                        && cwd
                            .as_ref()
                            .is_some_and(|cwd| cwd == &saved.working.path || cwd == &saved.source.path)
                }
                (Some(LaunchWorkspace::Root { folder }), None) => {
                    folder.as_ref().is_none_or(|folder| folder == &meta.cwd) && cwd.as_ref() == Some(&meta.cwd)
                }
                (None, None) => cwd.as_ref() == Some(&meta.cwd),
                _ => false,
            };
            let wanted = Wanted {
                mode: mode.as_deref(),
                model: model.as_deref(),
                effort: effort.as_deref(),
                switches: switches.as_ref(),
            };
            let default = self.default_instance_id();
            let start = self
                .project_preferences(Some(&ThreadProject::Chosen(id.clone())))?
                .for_send(default.as_deref());
            let selected = instance.as_ref().or(start.instance.as_ref()).or(default.as_ref());
            if !place_matches
                || !shares.is_empty()
                || wanted.changes(&meta)
                || selected != Some(&meta.harness_instance)
                || expected_start.as_deref().is_some_and(|expected| *expected != start)
            {
                return Err(changed());
            }
            let choices = self.first_choices(&meta.harness_instance, &meta.cwd, &start, StartRequest::Send(wanted))?;
            let access = if choices.mode == CONFIGURED_ACCESS && meta.mode != CONFIGURED_ACCESS {
                let dir = self.models_dir(&meta.harness_instance, Some(&meta.cwd));
                self.model_catalog(&meta.harness_instance, &dir)
                    .and_then(|offer| offer.initial_mode())
            } else {
                Some(&choices.mode)
            };
            if access != Some(&meta.mode)
                || (Wanted {
                    mode: None,
                    model: choices.model.as_deref(),
                    effort: choices.effort.as_deref(),
                    switches: Some(&choices.switches),
                })
                .changes(&meta)
            {
                return Err(changed());
            }
            *thread = Some(bound);
            *project = None;
            *expected_start = None;
            *workspace = Some(match copy {
                Some(saved) => LaunchWorkspace::ExistingCopy {
                    id: Some(saved.id),
                    path: Some(meta.cwd),
                },
                None => LaunchWorkspace::Root { folder: Some(meta.cwd) },
            });
            *cwd = None;
        }
        Ok(Some(send))
    }
}
