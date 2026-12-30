use super::{Done, Log, Pending, Plan, RequestOutcome, ReviewCopies, Service, removal};
use crate::project::recovery::Keeper;
use crate::project::recovery::integration::{Application, Source, check_git_starts};
use crate::service::unix_now;
use crate::settings::CopyRemovalCheck;
use crowbar_protocol::lever::CopyRetention;
use std::collections::VecDeque;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub(super) struct Schedule {
    period: CopyRetention,
    next: Option<Instant>,
    after: String,
    remaining: VecDeque<Application>,
}

impl Schedule {
    pub(super) fn listed(&mut self, period: CopyRetention, page: Vec<Application>) {
        if self.period == period
            && let Some(last) = page.last()
        {
            self.after.clone_from(&last.copy);
            self.remaining = page.into();
            self.next = None;
        }
    }
}

pub(super) struct Evidence {
    keeper: Keeper,
    settings: CopyRemovalCheck,
    application: Application,
    source: Source,
    registered: Vec<String>,
    period: CopyRetention,
}

impl Evidence {
    fn due(&self) -> bool {
        self.period.expired(self.application.at, unix_now())
    }

    pub(super) fn hold_result(&self) -> Option<(MutexGuard<'_, ()>, MutexGuard<'_, bool>)> {
        let held = self
            .application
            .hold_result(&self.keeper, &self.source, &self.registered)?;
        let settings = self.settings.hold()?;
        self.due().then_some((held, settings))
    }

    fn inspect(self, plan: Plan) -> Option<Box<Checked>> {
        let mut inspection = removal::inspect_for_retention(plan.review.clone());
        check_git_starts(Some(&self.keeper), &mut inspection);
        if !inspection.clean()
            || !self
                .application
                .matches_copy(&self.keeper, &self.source, &self.registered)
        {
            return None;
        }
        Some(Box::new(Checked {
            pending: Pending {
                plan,
                inspection,
                agent: None,
                at: Instant::now(),
            },
            evidence: self,
        }))
    }
}

pub(super) struct Checked {
    pending: Pending,
    evidence: Evidence,
}

impl Service {
    pub(in crate::service) fn next_copy_retention(&self) -> Option<Duration> {
        let period = self.copy_retention();
        let removals = &self.mcp.removals;
        if period.is_forever() || !removals.jobs.is_empty() {
            return None;
        }
        let schedule = &removals.schedule;
        Some(match schedule.next {
            Some(at) if schedule.period == period => at.saturating_duration_since(Instant::now()),
            _ => Duration::ZERO,
        })
    }

    fn retention_inputs(&self, plan: &Plan) -> Option<(Source, Vec<String>)> {
        let [row] = plan.review.copies.as_slice() else {
            return None;
        };
        let [users] = plan.users.as_slice() else { return None };
        let record = self.recorded();
        if self.checking_project_action(&row.copy.project) || !record.copy_source_visible(&row.copy).ok()? {
            return None;
        }
        Some((
            record.integration_source(&row.copy, users).ok()?,
            record.registered_identities().ok()??,
        ))
    }

    pub(super) fn advance_copy_retention(&mut self) {
        let period = self.copy_retention();
        if self.mcp.removals.schedule.period != period {
            self.mcp.removals.schedule = Schedule {
                period,
                ..Default::default()
            };
        }
        if self.next_copy_retention() != Some(Duration::ZERO) {
            return;
        }
        let Some(keeper) = self.recovery_keeper() else {
            self.mcp.removals.schedule.next = Some(Instant::now() + INTERVAL);
            return;
        };
        let schedule = &mut self.mcp.removals.schedule;
        let Some(application) = schedule.remaining.pop_front() else {
            let after = std::mem::take(&mut schedule.after);
            schedule.next = Some(Instant::now() + INTERVAL);
            let _ = self.mcp.removals.start(None, false, false, move || {
                Done::Applications(period, keeper.copy_applications(&after).unwrap_or_default())
            });
            return;
        };
        if !period.expired(application.at, unix_now()) {
            return;
        }
        let target = ReviewCopies::Copy {
            project: application.project.clone(),
            id: application.copy.clone(),
        };
        let Ok(plan) = self.removal_plan(target, None) else {
            return;
        };
        let Some((source, registered)) = self.retention_inputs(&plan) else {
            return;
        };
        let evidence = Evidence {
            keeper,
            settings: self.copy_removal_check(),
            application,
            source,
            registered,
            period,
        };
        let _ = self
            .mcp
            .removals
            .start(None, false, false, move || Done::Retention(evidence.inspect(plan)));
    }

    pub(super) fn reclaim_copy(&mut self, checked: Checked, log: &mut Log) -> RequestOutcome {
        let Checked { pending, evidence } = checked;
        if self.copy_retention() != evidence.period
            || !evidence.due()
            || !self.settings_file_unchanged()
            || self.unchanged_review(&pending).is_err()
            || !self
                .retention_inputs(&pending.plan)
                .is_some_and(|(source, registered)| source == evidence.source && registered == evidence.registered)
        {
            return RequestOutcome::default();
        }
        let Ok(entries) = self.record().begin_retention(&pending.plan, &pending.inspection) else {
            return RequestOutcome::default();
        };
        self.run_removal(None, false, entries, Some(evidence), log)
    }
}
