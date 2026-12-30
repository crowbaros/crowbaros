use super::{Service, store_failed};
use crate::log::{Event, Log};
use crate::project::recovery::{Act, Keeper, KeeperNotice, MAX_POINTS, Member, RecoveryJob};
use crate::project::{FolderJob, ProjectError};
use crate::service::wire::{RequestOutcome, error_outcome, unix_now};
use crate::store::{ChangeTarget, SelectedTurn};
use crowbar_protocol::lever::{ErrorCode, PreviewRecoveryPoint, RecoveryScope, RestoreRecoveryPoint};

fn not_kept() -> ProjectError {
    ProjectError::Filesystem(
        "Lever kept no files from before this turn. The thread may be archived, in another project or outside one."
            .into(),
    )
}

impl Service {
    pub(in crate::service) fn recovery_keeper(&mut self) -> Option<Keeper> {
        let state = self.recorded().state_dir()?.to_owned();
        let opening = !self.turns.changes.keeps() && Keeper::file(&state).exists();
        let keeper = self.turns.changes.keeper(&state)?.clone();
        if opening && let Ok(points) = self.recorded().goal_application_points(None) {
            self.turns.changes.check_links(points);
        }
        Some(keeper)
    }

    pub(super) fn begin_recovery_point(&mut self, target: &ChangeTarget, log: &mut Log) -> Option<(String, i64)> {
        self.recovery_keeper()?;
        match self.record().begin_recovery_point(target) {
            Ok(point) => Some((point, unix_now())),
            Err(error) => {
                store_failed(log, error.message());
                None
            }
        }
    }

    /// Cleans up what an earlier Lever left unfinished, and logs what could
    /// not be kept.
    pub(super) fn settle_recovery_points(&mut self, log: &mut Log) {
        if !self.turns.changes.keeps()
            && self
                .recorded()
                .state_dir()
                .is_some_and(|state| Keeper::file(state).exists())
        {
            self.recovery_keeper();
            self.prune_recovery_points(log);
        }
        for notice in self.turns.changes.keeping_notices() {
            match notice {
                KeeperNotice::Failed(failure) => {
                    let _ = log.write(Event::Error, &format!("recovery points: {failure}"));
                }
                KeeperNotice::Expired(points) => {
                    let events = self.record().expire_goal_applications(&points, log);
                    self.defer_broadcasts(events);
                }
            }
        }
    }

    /// Forgets the files kept for turns that are gone.
    pub(in crate::service) fn prune_recovery_points(&mut self, log: &mut Log) {
        match self.recorded().recovery_points() {
            Ok(live) => self.turns.changes.prune(live),
            Err(error) => store_failed(log, error.message()),
        }
    }

    fn recovery_job(&mut self, request: PreviewRecoveryPoint, act: Act) -> Result<RecoveryJob, ProjectError> {
        if request.scope.needs_turn() != (request.turn != 0) || request.turn > i64::MAX as u64 {
            return Err(ProjectError::Invalid(
                "Choose a turn for a file or a turn, and no turn for a task, group or thread.".into(),
            ));
        }
        if !matches!(request.scope, RecoveryScope::Turn)
            && matches!(&act, Act::Restore { include, .. } if !include.is_empty())
        {
            return Err(ProjectError::Invalid(
                "Files with uncertain ownership stay in place. Review the selection again.".into(),
            ));
        }
        let keeper = self.recovery_keeper().ok_or_else(not_kept)?;
        let record = self.recorded();
        let selected = record.recovery_turns(&request)?;
        let mut incomplete = selected.incomplete || selected.turns.len() > MAX_POINTS as usize;
        let mut members = Vec::new();
        let mut project = None;
        let mut locations = std::collections::HashMap::<String, ChangeTarget>::new();
        for SelectedTurn { thread, turn, task } in selected.turns.into_iter().take(MAX_POINTS as usize) {
            if self.turns.changes.has_turn(&thread, turn)
                || matches!(act, Act::Restore { .. }) && self.turns.has_working_turn(&thread)
            {
                return Err(ProjectError::Filesystem(
                    "A selected thread is still working. Stop it or wait until it ends.".into(),
                ));
            }
            let target = if let Some(target) = locations.get(&thread) {
                target.clone()
            } else {
                let Some(target) = record.change_target(&thread, turn)? else {
                    incomplete = true;
                    continue;
                };
                locations.insert(thread.clone(), target.clone());
                target
            };
            if project.get_or_insert_with(|| target.project.clone()) != &target.project {
                return Err(not_kept());
            }
            let Some((id, point)) = record.turn_point(&thread, turn, &target.project)? else {
                incomplete = true;
                continue;
            };
            members.push(Member {
                thread,
                turn,
                task,
                point,
                reports: record.turn_reports(id),
                scope: target.scope,
            });
        }
        let registered = record.registered_identities()?.ok_or_else(not_kept)?;
        Ok(RecoveryJob {
            keeper,
            settlement: Default::default(),
            thread: request.thread,
            turn: request.turn,
            selection: request.scope,
            members,
            incomplete,
            restore: request.restore,
            registered,
            project: project.ok_or_else(not_kept)?,
            act,
            now: unix_now(),
        })
    }

    fn start_recovery(&mut self, peer: u64, request: PreviewRecoveryPoint, act: Act) -> RequestOutcome {
        match self.recovery_job(request, act) {
            Ok(job) => self.check_folders(peer, FolderJob::Recovery(Box::new(job))),
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(in crate::service) fn preview_recovery_point(
        &mut self,
        peer: u64,
        request: PreviewRecoveryPoint,
    ) -> RequestOutcome {
        self.start_recovery(peer, request, Act::Preview)
    }

    pub(in crate::service) fn restore_recovery_point(
        &mut self,
        peer: u64,
        request: RestoreRecoveryPoint,
    ) -> RequestOutcome {
        if !matches!(request.scope, RecoveryScope::Task { .. } | RecoveryScope::Group { .. })
            && self.turns.has_working_turn(&request.thread)
        {
            return error_outcome(
                ErrorCode::Working,
                "This thread is working. Stop it or wait until it ends before putting files back.",
            );
        }
        let RestoreRecoveryPoint {
            thread,
            turn,
            restore,
            scope,
            digest,
            include,
        } = request;
        let act = Act::Restore {
            digest,
            include: include.into_iter().collect(),
        };
        self.start_recovery(
            peer,
            PreviewRecoveryPoint {
                thread,
                turn,
                scope,
                restore,
            },
            act,
        )
    }
}
