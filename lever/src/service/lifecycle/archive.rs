use super::{Broadcast, End, ErrorCode, Log, RequestOutcome, Service, WireEvent, WireReply, error_outcome};
use crate::project::ProjectError;
use crate::service::closing::window_names;
use crate::service::harness_gone::ProcessEnd;
use crate::service::projects::saved;
use crate::service::wire::{error_outcome_for_request, include_name};
use crate::store::ArchiveScope;
use crowbar_protocol::lever::ProjectArchivePreview;
use sha2::{Digest, Sha256};

struct Review {
    scope: ArchiveScope,
    scripts: Vec<String>,
    preview: ProjectArchivePreview,
}

fn failed(error: ProjectError, request: Option<&str>) -> RequestOutcome {
    let code = if matches!(error, ProjectError::Storage(_)) {
        ErrorCode::StorageError
    } else {
        ErrorCode::ProjectError
    };
    match request {
        Some(key) => error_outcome_for_request(code, error.message(), key),
        None => error_outcome(code, error.message()),
    }
}

fn members(scope: &ArchiveScope) -> Vec<String> {
    let members = scope.threads.iter().filter(|thread| thread.member);
    members.map(|thread| thread.id.clone()).collect()
}

fn archived_thread(thread: String, archived: bool) -> Broadcast {
    Broadcast {
        thread_id: thread.clone(),
        message: WireEvent::Archived { thread, archived }.into(),
    }
}

fn wait_fragment(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.into();
    }
    let head = width * 2 / 3;
    text.chars()
        .take(head)
        .chain(['…'])
        .chain(text.chars().skip(count - (width - head - 1)))
        .collect()
}

fn reminder_name(note: &str, what: &str) -> String {
    let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
    let what = what.split_whitespace().collect::<Vec<_>>().join(" ");
    let condition = wait_fragment(&what, 28);
    let preview = wait_fragment(&note, 57 - condition.chars().count());
    format!("{preview} · {condition}")
}

impl Service {
    fn archive_review(&self, project: &str) -> Result<Review, ProjectError> {
        let record = self.recorded();
        let scope = record.archive_scope(project)?;
        if !self.pending_copy_keys(project).is_empty()
            || self.launching_in_project(project)
            || self.checking_project_action(project)
            || self.changing_project(&scope)
            || self.waiting_for_saved_catalog(&scope)
            || scope.threads.iter().any(|thread| {
                let id = &thread.id;
                self.session_change_pending(id)
                    || record.end_unsaved(id)
                    || record.stop_pending(Some(id))
                    || self.turns.has_pending_steer(id)
                    || self.pending_discovery_send(id)
                    || self.setup_pending(id)
                    || self.untracked_project_action(id)
            })
        {
            return Err(ProjectError::Invalid(
                "A message, setup or project change is still in progress. Wait for it to finish and review again."
                    .into(),
            ));
        }
        let scripts = self.pending_actions.project_scripts(&scope);
        let mut preview = ProjectArchivePreview {
            project: project.into(),
            name: scope.project.name.clone(),
            primary: scope.project.primary.clone(),
            actions: scripts.len(),
            ..Default::default()
        };
        if let Some(open) = self.fulcrum.windows_of(&members(&scope)) {
            preview.windows = open.waited.len();
            preview.window_names = window_names(&open.waited);
        }
        let mut live = Vec::new();
        let mut reminders = std::collections::HashSet::new();
        for thread in &scope.threads {
            let requests = record.pending_requests(&thread.id);
            let working = thread.working || self.has_work_besides_session_jobs(&thread.id);
            preview.threads += usize::from(thread.member);
            preview.attached += usize::from(!thread.member);
            preview.working += usize::from(working);
            let asking = thread.pending_asks == 0 && self.fulcrum.waiting_on_person(&thread.id);
            preview.requests += requests.len() + thread.pending_asks + usize::from(asking);
            preview.queued += thread.queued.len();
            preview.reports += thread.reports.len();
            if !thread.member {
                include_name(&mut preview.attached_titles, &thread.title);
            }
            if working {
                include_name(&mut preview.working_titles, &thread.title);
            }
            for request in &requests {
                include_name(&mut preview.request_titles, &request.title);
            }
            for wait in &thread.waits {
                let schedule = wait.kind == "time";
                let names = if schedule {
                    preview.schedules += 1;
                    &mut preview.schedule_names
                } else {
                    preview.waits += 1;
                    &mut preview.wait_names
                };
                if names.len() >= 3 {
                    continue;
                }
                let what = self.later.label(wait);
                if let Some(note) = crate::service::later::wait_note(wait) {
                    if reminders.insert((schedule, what.clone(), note.clone())) {
                        names.push(reminder_name(&note, &what));
                    }
                } else {
                    include_name(names, &what);
                }
            }
            let group = self.session_wait(&thread.id).map(|wait| {
                preview.session_jobs += wait.jobs.len();
                wait.wait.clone()
            });
            live.push((working, asking, requests, group));
        }
        let bytes = serde_json::to_vec(&(&scope, &scripts, live))
            .map_err(|_| ProjectError::Storage("Could not check the project’s work.".into()))?;
        preview.revision = format!("{:x}", Sha256::digest(bytes));
        Ok(Review {
            scope,
            scripts,
            preview,
        })
    }

    pub(in crate::service) fn preview_project_archive(
        &mut self,
        project: &str,
        request: Option<String>,
    ) -> RequestOutcome {
        self.confirm_group_vacancies();
        let mut preview = match self.archive_review(project) {
            Ok(review) => review.preview,
            Err(error) => return failed(error, request.as_deref()),
        };
        preview.request = request;
        RequestOutcome {
            reply: Some(WireReply::ProjectArchivePreview(Box::new(preview)).into()),
            ..Default::default()
        }
    }

    pub(in crate::service) fn archive_project(
        &mut self,
        peer: u64,
        project: &str,
        revision: &str,
        request: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        self.confirm_group_vacancies();
        let review = match self.archive_review(project) {
            Ok(review) if review.preview.revision == revision => review,
            Ok(_) => {
                return failed(
                    ProjectError::Invalid("Work in this project changed. Review it again before archiving.".into()),
                    request.as_deref(),
                );
            }
            Err(error) => return failed(error, request.as_deref()),
        };
        let end = End::Project {
            project: project.into(),
            revision: revision.into(),
            request: request.clone(),
        };
        if let Some(waits) = self.wait_for_windows(peer, end, members(&review.scope), log) {
            return waits;
        }
        let stop = match self.record().archive_project(&review.scope) {
            Ok(stop) => stop,
            Err(error) => return failed(error, request.as_deref()),
        };
        let mut events = self.moved_waits(&stop.held);
        for (thread, dropped) in stop.dropped {
            events.extend(self.announce_dropped(&thread, dropped));
        }
        for script in review.scripts {
            self.pending_actions.cancel_script(&script);
        }
        for thread in review.scope.threads {
            let id = &thread.id;
            if thread.member {
                events.extend(self.close_private_requests(id, None, "archived", log));
            }
            self.cancel_saved_starts(Some(id), None);
            self.cancel_launches(Some(id), None);
            self.stop_project_actions(Some(id), None);
            events.extend(self.stop_attached(std::slice::from_ref(id), log));
            if thread.member {
                self.flush_pending_session_reset(id);
                events.extend(self.end_title_runs_for(id, log));
                self.waits.drop_thread(id);
                self.cancel_thread_captures(id, "This project was archived.");
                self.pending_actions.viewed().forget_thread(id);
                self.cleanup_thread_shares(id);
                let ended = self.end_thread_processes(id, ProcessEnd::ArchiveProject, log);
                events.extend(ended.broadcasts);
                self.reply_later_all(ended.replies);
                events.push(archived_thread(thread.id, true));
            }
        }
        self.flush_retired_allowances();
        self.project_archive_saved(project, Some(stop.archive), request, events)
    }

    pub(in crate::service) fn restore_project(
        &mut self,
        project: &str,
        archive: &str,
        request: Option<String>,
    ) -> RequestOutcome {
        let restored = match self.record().restore_project(project, archive) {
            Ok(threads) => threads,
            Err(error) => return failed(error, request.as_deref()),
        };
        let events = restored.into_iter().map(|id| archived_thread(id, false)).collect();
        self.project_archive_saved(project, None, request, events)
    }

    fn project_archive_saved(
        &self,
        project: &str,
        archive: Option<String>,
        request: Option<String>,
        mut events: Vec<Broadcast>,
    ) -> RequestOutcome {
        let mut outcome = match self.recorded().projects() {
            Ok(catalog) => RequestOutcome {
                reply: Some(
                    WireReply::ProjectArchived {
                        project: project.into(),
                        archive,
                        request,
                    }
                    .into(),
                ),
                ..saved(None, catalog)
            },
            Err(error) => failed(error, request.as_deref()),
        };
        events.append(&mut outcome.broadcasts);
        outcome.broadcasts = events;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_reminder_preview_keeps_room_for_both_the_note_and_its_condition(
            a in "[a-zA-Z日📖 \n]{0,250}", b in "[a-zA-Z月⏰ \t]{0,150}"
        ) {
            let note = format!("Check {a} here");
            let what = format!("Every {b} days");
            let preview = reminder_name(&note, &what);
            prop_assert!(preview.chars().count() <= 60);
            prop_assert!(!preview.contains(['\n', '\t']));
            let (summary, condition) = preview.split_once(" · ").unwrap();
            prop_assert!(summary.starts_with("Check ") && summary.ends_with(" here"));
            prop_assert!(condition.starts_with("Every ") && condition.ends_with(" days"));
        }
    }
}
