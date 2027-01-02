mod versions;

use super::{Confirmation, ErrorCode, Log, McpCall, RequestOutcome, Service, WireReply, error_outcome, mcp_result};
use crate::log::Event;
use crate::project::ProjectError;
use crate::project::copies::removal::{self, Approved, CHANGED, Inspection, Outcome, Plan};
use crate::project::recovery::integration::inspect_copies;
use crate::service::decode::MainCaller;
use crate::service::proposed::Proposed;
use crate::service::requests::{can_record_scope, public_scope};
use crate::service::turns::RequestTarget;
use crate::store::NewRequest;
use crowbar_protocol::lever::{CopyReview, CopyStorage, ReviewCopies, SendDelegate, VersionsRequest};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BUSY: &str = "Lever is checking or removing other copies. Try again when it finishes.";
const RETRY: &str = "Lever couldn’t finish removing the copies. Check folder access and restart Lever to finish.";
const EXPIRED: &str = "The review expired. Check the copies again before removing them.";
const PERSON: &str = "Only the main session responding to the person can ask to remove its task copies.";
const MAX_AGE: Duration = Duration::from_secs(300);

pub(in crate::service) struct Agent {
    thread: String,
    caller: Box<MainCaller>,
    mode: String,
}

impl Agent {
    fn current(&self, service: &Service) -> bool {
        service.recorded().may_ask_the_person(&self.thread, self.caller.turn)
            && self.caller.action_mode(service, &self.thread).as_ref() == Some(&self.mode)
    }
}

pub(super) struct Pending {
    plan: Plan,
    inspection: Inspection,
    agent: Option<Agent>,
    at: Instant,
}

impl Pending {
    fn refresh_titles(&mut self, current: &Plan) {
        for review in [&mut self.plan.review, &mut self.inspection.review] {
            for (row, now) in review.copies.iter_mut().zip(&current.review.copies) {
                if let (Some(user), Some(latest)) = (&mut row.used_by, &now.used_by)
                    && user.thread == latest.thread
                {
                    user.title.clone_from(&latest.title);
                }
            }
        }
    }

    fn check_plan(&self, current: Plan) -> Result<(), RequestOutcome> {
        if current != self.plan {
            return Err(refused(self.agent.is_some(), CHANGED));
        }
        Ok(())
    }
}

enum Done {
    Storage(CopyStorage),
    Review(Box<Pending>),
    Versions(Box<versions::Comparison>),
    Removed(Vec<Approved>, Vec<Outcome>),
}

struct Job {
    peer: Option<u64>,
    agent: bool,
    removing: bool,
    wake: UnixStream,
    result: mpsc::Receiver<Done>,
}

#[derive(Default)]
pub(super) struct Removals {
    pending: HashMap<String, Pending>,
    jobs: Vec<Job>,
}

impl Removals {
    pub(super) fn active(&self, peer: u64) -> bool {
        self.jobs.iter().any(|job| job.peer == Some(peer))
    }

    pub(super) fn disconnect(&mut self, peer: u64) {
        for job in &mut self.jobs {
            if job.peer == Some(peer) {
                job.peer = None;
            }
        }
    }

    fn start(
        &mut self,
        peer: Option<u64>,
        agent: bool,
        removing: bool,
        run: impl FnOnce() -> Done + Send + 'static,
    ) -> std::io::Result<()> {
        let (wake, signal) = UnixStream::pair()?;
        let (send, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("project-copies".into())
            .spawn(move || {
                let _ = send.send(run());
                drop(signal);
            })?;
        self.jobs.push(Job {
            peer,
            agent,
            removing,
            wake,
            result,
        });
        Ok(())
    }
}

fn refused(agent: bool, message: &str) -> RequestOutcome {
    if agent {
        RequestOutcome {
            reply: Some(mcp_result(false, message.into(), None)),
            ..Default::default()
        }
    } else {
        error_outcome(ErrorCode::Refused, message)
    }
}

fn failure(agent: bool, error: &ProjectError) -> RequestOutcome {
    if matches!(error, ProjectError::Storage(_)) {
        refused(
            agent,
            "Lever couldn’t read or save the record of these copies. Try again.",
        )
    } else {
        refused(agent, error.message())
    }
}

fn review_reply(review: CopyReview) -> RequestOutcome {
    RequestOutcome {
        reply: Some(WireReply::CopyReview(Box::new(review)).into()),
        ..Default::default()
    }
}

fn target(arguments: &Value) -> Option<ReviewCopies> {
    let args = arguments.as_object().filter(|args| args.len() == 1)?;
    let (key, value) = args.iter().next()?;
    let name = value.as_str().filter(|s| !s.is_empty() && s.len() <= 128)?;
    match key.as_str() {
        "task" => Some(ReviewCopies::Task { task: name.into() }),
        "group" => Some(ReviewCopies::Group { group: name.into() }),
        _ => None,
    }
}

impl Service {
    pub(super) fn agent_remove_copies(&mut self, peer: u64, thread: &str, call: &McpCall<'_>) -> RequestOutcome {
        if self.mcp.confirmations.contains_key(&peer) || self.pending_thread_calls().any(|other| other == peer) {
            return refused(true, BUSY);
        }
        let Some(target) = target(call.arguments) else {
            return refused(true, "Give one task or group ID from this thread’s receipt.");
        };
        let Some(caller) = self.claim_main_call(thread, call, None) else {
            return refused(true, PERSON);
        };
        let Some(mode) = caller.action_mode(self, thread) else {
            return refused(true, PERSON);
        };
        let agent = Agent {
            thread: thread.into(),
            caller,
            mode,
        };
        self.review_copies(peer, target, Some(agent))
    }

    fn confirming_copy_return(&self, id: &str) -> bool {
        self.mcp.confirmations.values().any(|confirmation| {
            let Confirmation::Action(held) = confirmation else {
                return false;
            };
            let Some(work) = &held.approval.work else {
                return false;
            };
            std::iter::once(&work.shown)
                .chain(&work.elsewhere)
                .chain(&work.system_copy)
                .flat_map(|placement| &placement.members)
                .filter_map(Proposed::own_copy)
                .any(|copy| copy.id == id)
        })
    }

    fn checking_copy_return(&self, users: &[String]) -> bool {
        self.returning_children().any(|id| users.contains(id))
            || self
                .delegates_being_checked()
                .chain(self.pending_send_delegates())
                .chain(self.capturing_delegates())
                .any(|target| {
                    let SendDelegate::Saved { choice } = target else {
                        return false;
                    };
                    choice
                        .members
                        .iter()
                        .filter_map(|member| member.continue_child.as_ref())
                        .any(|id| users.contains(id))
                })
    }

    fn removal_plan(&self, target: ReviewCopies, agent: Option<&Agent>) -> Result<Plan, RequestOutcome> {
        if agent.is_some_and(|agent| !agent.current(self)) {
            return Err(refused(true, PERSON));
        }
        let mut plan = self.checked_copies(target, agent.map(|a| a.thread.as_str()))?;
        let record = self.recorded();
        for (row, users) in plan.review.copies.iter_mut().zip(&plan.users) {
            if row.blocked.is_none()
                && (self.confirming_copy_return(&row.copy.id)
                    || self.checking_copy_return(users)
                    || record
                        .selected_for_return(&row.copy)
                        .map_err(|e| failure(agent.is_some(), &e))?)
            {
                let reason = "This copy is reserved for a teammate. Check the parent thread for a queued message or request, or wait for the parent’s turn to end.";
                if !matches!(plan.review.target, ReviewCopies::Project { .. }) {
                    return Err(refused(agent.is_some(), reason));
                }
                row.blocked = Some(reason.into());
            }
        }
        if plan
            .review
            .copies
            .iter()
            .any(|row| self.mcp.integrations.uses(&row.copy.id))
        {
            return Err(refused(
                agent.is_some(),
                "Lever is applying changes from this copy. Review it again shortly.",
            ));
        }
        Ok(plan)
    }

    pub(super) fn available_copies(&self, target: ReviewCopies, owner: Option<&str>) -> Result<Plan, RequestOutcome> {
        let plan = self.checked_copies(target, owner)?;
        if !plan.prepared_only.is_empty() {
            return Err(refused(owner.is_some(), removal::RESERVED));
        }
        Ok(plan)
    }

    fn checked_copies(&self, target: ReviewCopies, owner: Option<&str>) -> Result<Plan, RequestOutcome> {
        let record = self.recorded();
        let mut plan = record
            .removal_plan(target, owner)
            .map_err(|e| failure(owner.is_some(), &e))?;
        self.check_copy_users(&mut plan);
        if !matches!(plan.review.target, ReviewCopies::Project { .. })
            && let Some(reason) = plan.review.copies.iter().find_map(|row| row.blocked.as_deref())
        {
            return Err(refused(owner.is_some(), reason));
        }
        Ok(plan)
    }

    fn copy_harnesses(&self, plan: &Plan) -> Vec<(u32, u64)> {
        plan.users
            .iter()
            .flatten()
            .filter_map(|id| {
                let harness = self.thread_harness(id)?;
                harness.pid().zip(harness.start_time())
            })
            .collect()
    }

    fn check_copy_users(&self, plan: &mut Plan) {
        let _pass = crate::sys::cleanup_pass();
        let record = self.recorded();
        for (row, users) in plan.review.copies.iter_mut().zip(&plan.users) {
            if row.blocked.is_some() {
                continue;
            }
            let reason = if self.copy_pending(&row.copy.project, &row.copy.key)
                || self.reopening_copy(&row.copy.id)
                || self.launching_copy(&row.copy.id)
            {
                "This copy is still being prepared. Wait for setup to finish."
            } else if self.action_uses_copy(&row.copy)
                || users.iter().any(|id| {
                    self.session_wait(id).is_some()
                        || record.has_moved_command(id)
                        || self.processes_using_copy(id)
                        || self.pending_actions.running_script(id)
                        || self.untracked_project_action(id)
                })
            {
                "A command is using this copy. Stop it or wait for it to finish."
            } else if users.iter().any(|id| {
                self.has_work_to_stop(id)
                    || self.thread_busy(id)
                    || self.waiting_on_person(id)
                    || self.checking_automatic_start(id)
                    || self.checking_thread_send(id)
                    || self.pending_discovery_send(id)
                    || self.project_action_before_start(id)
                    || record.holds_work(id)
                    || record.end_unsaved(id)
                    || record.stop_pending(Some(id))
            }) {
                "A turn or task is using this copy. Stop it or wait for it to finish."
            } else {
                continue;
            };
            row.blocked = Some(reason.into());
        }
    }

    pub(in crate::service) fn copy_storage(&mut self, peer: u64) -> RequestOutcome {
        if self.mcp.removals.jobs.len() >= 4 {
            return refused(false, BUSY);
        }
        let copies = match self.recorded().copies_directory() {
            Ok(path) => path,
            Err(error) => return failure(false, &error),
        };
        if self
            .mcp
            .removals
            .start(Some(peer), false, false, move || {
                Done::Storage(removal::storage(&copies))
            })
            .is_err()
        {
            return refused(false, BUSY);
        }
        RequestOutcome::default()
    }

    pub(in crate::service) fn versions(&mut self, peer: u64, request: VersionsRequest) -> RequestOutcome {
        if self.mcp.removals.jobs.len() >= 4 {
            return refused(false, BUSY);
        }
        self.release_drained_copies();
        let plan = match versions::Review::prepare(&request, &self.recorded(), |plan| self.check_copy_users(plan)) {
            Ok(plan) => plan,
            Err(reason) => return refused(false, reason),
        };
        if self
            .mcp
            .removals
            .start(Some(peer), false, false, move || {
                Done::Versions(Box::new(plan.inspect(request)))
            })
            .is_err()
        {
            return refused(false, BUSY);
        }
        RequestOutcome::default()
    }

    fn versions_result(&mut self, checked: versions::Comparison) -> RequestOutcome {
        self.release_drained_copies();
        let current = versions::Review::prepare(&checked.request, &self.recorded(), |plan| self.check_copy_users(plan));
        let save = checked.request.selected.is_some();
        let review = match current.and_then(|current| checked.finish(current)) {
            Ok(review) => review,
            Err(reason) => return refused(false, reason),
        };
        let broadcasts = if save {
            if self.mcp.integrations.applying_choice(&review.group) {
                return refused(
                    false,
                    "Lever is applying changes from this choice. Review the versions again when it finishes.",
                );
            }
            let Ok(events) = self.record().save_versions(&review) else {
                return refused(false, "Lever couldn’t save your choice. Compare the versions again.");
            };
            events
        } else {
            Vec::new()
        };
        RequestOutcome {
            reply: Some(WireReply::Versions(Box::new(review)).into()),
            broadcasts,
            ..Default::default()
        }
    }

    pub(in crate::service) fn review_copies(
        &mut self,
        peer: u64,
        target: ReviewCopies,
        agent: Option<Agent>,
    ) -> RequestOutcome {
        let bridge = agent.is_some();
        if self.mcp.removals.jobs.len() >= 4 {
            return refused(bridge, BUSY);
        }
        self.release_drained_copies();
        let plan = match self.removal_plan(target, agent.as_ref()) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        let keeper = self.recovery_keeper();
        let harnesses = self.copy_harnesses(&plan);
        let started = self.mcp.removals.start(Some(peer), bridge, false, move || {
            let inspection = inspect_copies(keeper.as_ref(), &plan, &harnesses);
            Done::Review(Box::new(Pending {
                plan,
                inspection,
                agent,
                at: Instant::now(),
            }))
        });
        if started.is_err() {
            return refused(bridge, BUSY);
        }
        RequestOutcome::default()
    }

    fn current_review(&self, pending: &Pending) -> Result<Plan, RequestOutcome> {
        let bridge = pending.agent.is_some();
        if pending.at.elapsed() >= MAX_AGE {
            return Err(refused(bridge, EXPIRED));
        }
        if let Some(reason) = pending
            .inspection
            .review
            .copies
            .iter()
            .find_map(|row| row.blocked.as_deref())
        {
            return Err(refused(bridge, reason));
        }
        self.removal_plan(pending.plan.review.target.clone(), pending.agent.as_ref())
    }

    fn unchanged_review(&self, pending: &Pending) -> Result<(), RequestOutcome> {
        pending.check_plan(self.current_review(pending)?)
    }

    fn offer_removal(&mut self, peer: u64, mut pending: Pending, log: &mut Log) -> RequestOutcome {
        if matches!(pending.plan.review.target, ReviewCopies::Project { .. }) {
            return review_reply(pending.inspection.review);
        }
        let current = match self.current_review(&pending) {
            Ok(current) => current,
            Err(outcome) => return outcome,
        };
        if !pending.inspection.review.discard {
            pending.refresh_titles(&current);
        }
        if let Err(outcome) = pending.check_plan(current) {
            return outcome;
        }
        let review = &pending.inspection.review;
        let Some(agent) = &pending.agent else {
            let cache = &mut self.mcp.removals.pending;
            cache.retain(|_, p| p.at.elapsed() < MAX_AGE);
            if cache.len() >= 32
                && let Some(oldest) = cache.iter().min_by_key(|(_, p)| p.at).map(|(key, _)| key.clone())
            {
                cache.remove(&oldest);
            }
            let key = crate::sys::random_hex(32);
            let mut review = review.clone();
            review.confirmation = Some(key.clone());
            cache.insert(key, pending);
            return review_reply(review);
        };
        if self.mcp.confirmations.contains_key(&peer) || self.pending_thread_calls().any(|other| other == peer) {
            return refused(true, BUSY);
        }
        let mut detail = review.consequence().to_owned();
        if let ReviewCopies::Group { group } = &review.target {
            let _ = write!(detail, "\nGroup {group}");
        }
        for row in &review.copies {
            let _ = write!(
                detail,
                "\n\n{} · {}\n{}",
                row.copy.id,
                row.heading(),
                row.work.describe()
            );
        }
        if detail.len() > 16 * 1024
            || !can_record_scope(&detail)
            || !public_scope(self.secret_files(), &agent.thread, &Value::String(detail.clone()))
        {
            return refused(
                true,
                "The full review can’t be shown here. Ask the person to review the copies in the drawer.",
            );
        }
        let answers = [
            ("once".into(), review.action().into()),
            ("no".into(), "Keep copies".into()),
        ];
        let request = NewRequest {
            thread_id: &agent.thread,
            turn_number: agent.caller.turn,
            act: None,
            subagent: None,
            kind: "other",
            title: review.question(),
            detail: Some(&detail),
            path: None,
            answers: &answers,
            questions: &[],
        };
        let event = match self.record().request_waits(&request, RequestTarget::Bridge(peer), log) {
            Ok(event) => event,
            Err((_, message)) => return refused(true, message),
        };
        self.mcp
            .confirmations
            .insert(peer, Confirmation::Removal(Box::new(pending)));
        RequestOutcome {
            broadcasts: vec![event],
            ..Default::default()
        }
    }

    pub(in crate::service) fn confirm_copy_removal(&mut self, peer: u64, key: &str, log: &mut Log) -> RequestOutcome {
        let Some(pending) = self.mcp.removals.pending.remove(key) else {
            return refused(false, EXPIRED);
        };
        self.approve_removal(peer, pending, log)
    }

    pub(super) fn approve_removal(&mut self, peer: u64, mut pending: Pending, log: &mut Log) -> RequestOutcome {
        let review = &mut pending.inspection.review;
        if !review.discard && review.copies.iter().any(|row| row.work.unique()) {
            review.discard = true;
            return self.offer_removal(peer, pending, log);
        }
        if let Err(outcome) = self.unchanged_review(&pending) {
            return outcome;
        }
        let agent = pending.agent.as_ref().map(|agent| agent.thread.as_str());
        if self.mcp.removals.jobs.len() >= 4 {
            return refused(agent.is_some(), BUSY);
        }
        let entries = match self
            .record()
            .begin_removal(&pending.plan, agent, &pending.inspection.seals)
        {
            Ok(approved) => approved,
            Err(error) => return failure(agent.is_some(), &error),
        };
        let harnesses = self.copy_harnesses(&pending.plan);
        self.run_removal(Some(peer), agent.is_some(), entries, harnesses, log)
    }

    fn run_removal(
        &mut self,
        peer: Option<u64>,
        agent: bool,
        entries: Vec<Approved>,
        harnesses: Vec<(u32, u64)>,
        log: &mut Log,
    ) -> RequestOutcome {
        let started = self.mcp.removals.start(peer, agent, true, move || {
            let outcomes = entries
                .chunk_by(|a, b| a.removal.batch == b.removal.batch)
                .flat_map(|batch| removal::remove(batch, &harnesses))
                .collect();
            Done::Removed(entries, outcomes)
        });
        if started.is_err() {
            let _ = log.write(Event::Error, RETRY);
            return refused(agent, RETRY);
        }
        RequestOutcome::default()
    }

    pub fn resume_copy_removals(&mut self, log: &mut Log) {
        let saved = self.recorded().interrupted_removals();
        if !saved.as_ref().is_ok_and(|recovery| !recovery.held) {
            let _ = log.write(Event::Error, RETRY);
        }
        if let Ok(recovery) = saved
            && !recovery.pending.is_empty()
        {
            self.run_removal(None, false, recovery.pending, Vec::new(), log);
        }
    }

    pub(in crate::service) fn removal_fds(&self) -> impl Iterator<Item = RawFd> {
        self.mcp.removals.jobs.iter().map(|job| job.wake.as_raw_fd())
    }

    pub(in crate::service) fn advance_removals(&mut self, log: &mut Log) -> Vec<(Option<u64>, RequestOutcome)> {
        let mut replies = Vec::new();
        for job in std::mem::take(&mut self.mcp.removals.jobs) {
            let mut outcome = match job.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.mcp.removals.jobs.push(job);
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = log.write(Event::Error, "A copy worker stopped unexpectedly.");
                    refused(job.agent, if job.removing { RETRY } else { BUSY })
                }
                Ok(Done::Storage(total)) => RequestOutcome {
                    reply: Some(WireReply::CopyStorage(total).into()),
                    ..Default::default()
                },
                Ok(Done::Review(pending)) => {
                    let Some(peer) = job.peer else { continue };
                    self.offer_removal(peer, *pending, log)
                }
                Ok(Done::Versions(_)) if job.peer.is_none() => continue,
                Ok(Done::Versions(checked)) => self.versions_result(*checked),
                Ok(Done::Removed(entries, outcomes)) => self.removal_result(job.agent, &entries, &outcomes, log),
            };
            if job.peer.is_none() {
                outcome.reply = None;
            }
            replies.push((job.peer, outcome));
        }
        replies
    }

    fn removal_result(
        &mut self,
        agent: bool,
        entries: &[Approved],
        outcomes: &[Outcome],
        log: &mut Log,
    ) -> RequestOutcome {
        let Ok(broadcasts) = self.record().settle_removals(entries, outcomes) else {
            let _ = log.write(Event::Error, RETRY);
            return refused(agent, RETRY);
        };
        self.prune_recovery_points(log);
        let mut result = if outcomes.iter().any(|x| matches!(x, Outcome::Interrupted)) {
            let _ = log.write(Event::Error, RETRY);
            refused(agent, RETRY)
        } else if let Some(error) = outcomes.iter().find_map(|x| match x {
            Outcome::Kept(error) => Some(error),
            _ => None,
        }) {
            failure(agent, error)
        } else {
            let copies = entries.iter().map(|entry| entry.copy.id.clone()).collect::<Vec<_>>();
            let reply = if agent {
                mcp_result(true, json!({"removed":copies}).to_string(), None)
            } else {
                WireReply::CopiesRemoved { copies }.into()
            };
            RequestOutcome {
                reply: Some(reply),
                ..Default::default()
            }
        };
        result.broadcasts = broadcasts;
        result
    }
}
