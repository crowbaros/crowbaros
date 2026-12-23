use super::thread_access::within;
use super::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, mode_set, thread_updated};
use super::{HarnessKey, Service};
use crate::factory;
use crate::handoff::{self, HandoffReason};
use crate::harness::Harness;
use crate::log::Log;
use crate::store::{SideLink, ThreadMeta};
use crowbar_protocol::lever::{AccessMode, ClientRequest, ErrorCode, Review, WriteScope, canonical_mode_name};

pub(super) const CANNOT_DELEGATE: &str =
    "Side can’t give tasks, reviews or research to other threads or launch one. Ask for that in the parent thread.";

const OVER_PARENT: &str =
    "Side can’t have more access than its parent. Change the parent’s access first or make this Side independent.";
const STAYS_WITH_PARENT: &str = "Side stays in its parent’s folder and harness. Make it independent to change them.";

fn storage(err: String) -> RequestOutcome {
    error_outcome(ErrorCode::StorageError, &err)
}

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

fn full_access(mode: &str) -> bool {
    mode == "full-access"
        || AccessMode::parse(mode)
            .is_some_and(|mode| mode.writes == WriteScope::Unrestricted && mode.review == Review::Never)
}

pub(super) fn known(mode: &str) -> bool {
    canonical_mode_name(mode).is_some() || AccessMode::parse(mode).is_some()
}

fn asks_when_boxed(mut mode: AccessMode) -> AccessMode {
    if mode.writes != WriteScope::Unrestricted && mode.review == Review::Never {
        mode.review = Review::OnRequest;
    }
    mode
}

fn covered(mode: &str, ceiling: &str) -> bool {
    match (AccessMode::parse(mode), AccessMode::parse(ceiling)) {
        (Some(mode), Some(ceiling)) => asks_when_boxed(mode).within(asks_when_boxed(ceiling)),
        _ => within(mode, ceiling) || full_access(ceiling) && known(mode),
    }
}

fn capped(mode: &str, ceiling: &str) -> Option<String> {
    if covered(mode, ceiling) {
        return Some(mode.to_owned());
    }
    if AccessMode::parse(mode).is_some() == AccessMode::parse(ceiling).is_some() && covered(ceiling, mode) {
        return Some(ceiling.to_owned());
    }
    match (AccessMode::parse(mode), AccessMode::parse(ceiling)) {
        (Some(mode), Some(ceiling)) => {
            let writes = mode.writes.min(ceiling.writes);
            let workspace = writes == WriteScope::Workspace;
            let review = [Review::Untrusted, Review::OnRequest]
                .into_iter()
                .find(|review| [mode.review, ceiling.review].contains(review))
                .unwrap_or(Review::Never);
            Some(
                AccessMode {
                    writes,
                    review,
                    automatic: mode.automatic && ceiling.automatic,
                    network: writes == WriteScope::Unrestricted || workspace && mode.network && ceiling.network,
                    exclude_tmp: workspace && (mode.exclude_tmp || ceiling.exclude_tmp),
                    exclude_tmpdir: workspace && (mode.exclude_tmpdir || ceiling.exclude_tmpdir),
                }
                .id(),
            )
        }
        (None, None) if canonical_mode_name(mode).is_some() && canonical_mode_name(ceiling).is_some() => {
            Some("ask-first".into())
        }
        _ => None,
    }
}

impl Service {
    pub(super) fn may_delegate(&self, thread: &str) -> bool {
        matches!(self.recorded().side_parent(thread), Ok(None))
    }

    pub(super) fn refuse_side_work(&self, thread: &str, request: &ClientRequest) -> Option<RequestOutcome> {
        let starts_work = matches!(
            request,
            ClientRequest::LaunchThread(_)
                | ClientRequest::Review(_)
                | ClientRequest::Research(_)
                | ClientRequest::Desktop(_)
                | ClientRequest::Recheck { .. }
                | ClientRequest::RecoverTasks(_)
                | ClientRequest::ReviewTargets { .. }
                | ClientRequest::ForkThread(_)
                | ClientRequest::Send { thread: None, .. }
                | ClientRequest::Send { delegate: Some(_), .. }
        );
        (starts_work && !self.may_delegate(thread)).then(|| error_outcome(ErrorCode::Unauthorized, CANNOT_DELEGATE))
    }

    pub(super) fn access_now(&self, thread: &str, meta: &ThreadMeta) -> String {
        let planning = || {
            self.thread_harness(thread)
                .and_then(Harness::planning)
                .unwrap_or_else(|| self.recorded().planning(thread).unwrap_or(true))
        };
        let ceiling = if AccessMode::parse(&meta.mode).is_some() {
            "read-only"
        } else {
            "plan"
        };
        capped(&meta.mode, ceiling)
            .filter(|_| planning())
            .unwrap_or_else(|| meta.mode.clone())
    }

    fn side_ceiling(&self, side: &ThreadMeta, parent: &str) -> Result<String, RequestOutcome> {
        let record = self.recorded();
        let Some(meta) = record.meta(parent).map_err(storage)? else {
            return Err(refused(
                "The parent thread is gone. Make this Side independent to keep working.",
            ));
        };
        if record.archived(parent).map_err(storage)? || record.being_deleted(parent) {
            return Err(refused(
                "Restore the parent thread or make this Side independent to keep working.",
            ));
        }
        if meta.cwd != side.cwd {
            return Err(refused(
                "The parent moved to another folder. Make this Side independent to keep working here.",
            ));
        }
        Ok(self.access_now(parent, &meta))
    }

    pub(super) fn check_side_choice(
        &self,
        thread: &str,
        instance: Option<&str>,
        mode: Option<&str>,
    ) -> Result<(), (ErrorCode, String)> {
        let record = self.recorded();
        let failed = |err| (ErrorCode::StorageError, err);
        let Some(link) = record
            .side_link(thread)
            .map_err(failed)?
            .filter(|link| !link.independent)
        else {
            return Ok(());
        };
        let Some(side) = record.meta(thread).map_err(failed)? else {
            return Ok(());
        };
        if instance.is_some_and(|id| side.harness_instance.as_deref() != Some(id)) {
            return Err((ErrorCode::Refused, STAYS_WITH_PARENT.into()));
        }
        let Some(mode) = mode else {
            return Ok(());
        };
        let ceiling = self.side_ceiling(&side, &link.parent).map_err(|outcome| {
            let reason = outcome.reply.as_ref().and_then(|reply| reply.refusal_message());
            (ErrorCode::Refused, reason.unwrap_or(OVER_PARENT).to_owned())
        })?;
        if covered(mode, &ceiling) {
            Ok(())
        } else {
            Err((ErrorCode::InvalidMode, OVER_PARENT.into()))
        }
    }

    pub(super) fn check_side_folder(&self, thread: &str) -> Result<(), (ErrorCode, String)> {
        match self.recorded().side_link(thread) {
            Ok(None) => Ok(()),
            Ok(Some(link)) if link.independent => Err((
                ErrorCode::Refused,
                "This thread stays in the folder it was given. Start a new thread to work elsewhere.".into(),
            )),
            Ok(Some(_)) => Err((ErrorCode::Refused, STAYS_WITH_PARENT.into())),
            Err(err) => Err((ErrorCode::StorageError, err)),
        }
    }

    pub(super) fn hold_side(
        &mut self,
        thread: &str,
        meta: &mut ThreadMeta,
        requested: Option<&str>,
    ) -> Result<(), RequestOutcome> {
        let link = self.recorded().side_link(thread).map_err(storage)?;
        let Some(link) = link.filter(SideLink::works_beside) else {
            return Ok(());
        };
        let ceiling = self.side_ceiling(meta, &link.parent)?;
        if let Some(mode) = requested {
            if !covered(mode, &ceiling) {
                return Err(error_outcome(ErrorCode::InvalidMode, OVER_PARENT));
            }
            return self.record().forget_side_choice(thread).map_err(storage);
        }
        let chosen = link.chosen.unwrap_or_else(|| meta.mode.clone());
        if !known(&chosen) || self.thread_busy(thread) && covered(&meta.mode, &ceiling) {
            return Ok(());
        }
        let Some(mode) = capped(&chosen, &ceiling) else {
            return Err(refused(
                "Lever can’t compare this Side’s access with its parent’s now. Choose the parent’s access again or make this Side independent.",
            ));
        };
        if mode == meta.mode {
            return Ok(());
        }
        self.record().hold_side(thread, &mode, &chosen).map_err(storage)?;
        self.defer_broadcast(thread_updated(
            thread,
            ThreadChange {
                mode: Some(mode.clone()),
                ..ThreadChange::default()
            },
        ));
        meta.mode = mode;
        Ok(())
    }

    pub(super) fn hold_sides_of(&mut self, parent: &str) -> Vec<Broadcast> {
        for side in self.recorded().sides_beside(parent).unwrap_or_default() {
            self.hold_now(&side);
        }
        self.take_deferred_broadcasts()
    }

    pub(super) fn hold_now(&mut self, side: &str) {
        if let Ok(Some(mut meta)) = self.recorded().meta(side) {
            let _ = self.hold_side(side, &mut meta, None);
        }
    }

    pub(super) fn sides_over_parent(&self) -> Vec<String> {
        self.turns
            .attached_sides()
            .filter(|(side, parent)| self.over_parent(side, parent))
            .map(|(side, _)| side.to_owned())
            .collect()
    }

    fn over_parent(&self, side: &str, parent: &str) -> bool {
        let active = self.turns.working_turn(side);
        if active.is_some_and(|active| active.stop_asked.is_some()) {
            return false;
        }
        let live = self
            .thread_harness(side)
            .filter(|_| !self.settling(side))
            .and_then(|harness| harness.session_current_mode(harness.session_for_thread(side)?));
        let modes = [active.map(|active| active.mode.as_str()), live];
        if modes == [None, None] {
            return false;
        }
        let record = self.recorded();
        let (Ok(Some(own)), Ok(Some(meta))) = (record.meta(side), record.meta(parent)) else {
            return false;
        };
        if !matches!(record.side_parent(side), Ok(Some(_))) {
            return false;
        }
        let ceiling = self.access_now(parent, &meta);
        own.cwd != meta.cwd
            || modes
                .into_iter()
                .flatten()
                .any(|mode| known(mode) && !covered(mode, &ceiling))
    }

    pub(super) fn side_guide(&self, side: &str) -> Option<String> {
        let link = self.recorded().side_link(side).ok()?.filter(|link| !link.independent)?;
        let messages = self
            .instance_config(&link.instance)
            .is_some_and(|instance| factory::describe(instance.kind).identifies_review_caller);
        Some(handoff::side_guide(&link.parent, messages))
    }

    pub(super) fn side_handoff(&self, side: &str, turn: u64) -> Option<String> {
        let history = self.recorded().side_history_for(side).ok()?.or_else(|| {
            let attachments = self.recorded().attachments_dir(side);
            let record = self.recorded().as_stored(side).ok().flatten()?;
            handoff::render_thread_handoff_for_reason(
                &record,
                HandoffReason::Side,
                Some(turn),
                handoff::MAX_HANDOFF_BYTES,
                attachments.as_deref(),
            )
        });
        let parts: Vec<_> = self.side_guide(side).into_iter().chain(history).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    pub(super) fn read_only_side(&self, thread: &str) -> Result<Option<SideLink>, String> {
        Ok(self.recorded().side_link(thread)?.filter(|link| link.read_only))
    }

    pub(super) fn release_side(&mut self, side: &str, mode: &str, log: &mut Log) -> RequestOutcome {
        let private = match self.recorded().meta(side) {
            Ok(meta) => meta
                .and_then(|meta| meta.session_continuation_key)
                .is_some_and(|key| factory::private_review_store(&key)),
            Err(err) => return storage(err),
        };
        match self.record().release_side(side, mode, !private) {
            Ok(true) => {}
            Ok(false) => return refused("This Side changed. Check its access and try again."),
            Err(err) => return storage(err),
        }
        self.stop_harness_slot(&HarnessKey::Thread(side.to_owned()), "to change the Side’s access", log);
        if private && let Err(err) = self.recorded().remove_review_home(side) {
            let _ = log.write(
                crate::log::Event::Error,
                &format!("could not remove the private review home for {side}: {err}"),
            );
        }
        mode_set(side, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::{capped, covered, full_access};
    use crowbar_protocol::lever::{AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS, Review, WriteScope};

    fn modes() -> Vec<String> {
        let mut modes: Vec<String> = ["plan", "ask-first", "accept-edits", "auto", "full-access"]
            .map(str::to_owned)
            .into();
        for writes in [WriteScope::ReadOnly, WriteScope::Workspace, WriteScope::Unrestricted] {
            for review in [Review::Untrusted, Review::OnRequest, Review::Never] {
                for bits in 0..16 {
                    let mode = AccessMode {
                        writes,
                        review,
                        automatic: bits & 1 != 0,
                        network: bits & 2 != 0,
                        exclude_tmp: bits & 4 != 0,
                        exclude_tmpdir: bits & 8 != 0,
                    };
                    if AccessMode::parse(&mode.id()) == Some(mode) {
                        modes.push(mode.id());
                    }
                }
            }
        }
        modes
    }

    #[test]
    fn a_capped_mode_never_exceeds_the_side_or_its_parent() {
        let modes = modes();
        for ceiling in &modes {
            assert!(covered(ceiling, ceiling), "{ceiling}");
            for mode in &modes {
                let same_kind = AccessMode::parse(mode).is_some() == AccessMode::parse(ceiling).is_some();
                match capped(mode, ceiling) {
                    Some(held) => {
                        assert!(
                            covered(&held, mode) && covered(&held, ceiling),
                            "{mode} {ceiling} {held}"
                        );
                        assert_eq!(held == *mode, covered(mode, ceiling), "{mode} {ceiling} {held}");
                    }
                    None => assert!(!same_kind, "{mode} {ceiling}"),
                }
                if covered(mode, ceiling)
                    && let (Some(next), Some(prior)) = (AccessMode::parse(mode), AccessMode::parse(ceiling))
                {
                    assert!(next.writes <= prior.writes && (prior.network || !next.network));
                    assert!(prior.review != Review::Untrusted || next.review == Review::Untrusted);
                    assert!(next.writes != WriteScope::Unrestricted || full_access(ceiling) || !full_access(mode));
                }
            }
            for unknown in [CHOOSE_ACCESS, CONFIGURED_ACCESS, "unknown"] {
                assert!(!covered(unknown, ceiling), "{unknown} {ceiling}");
                assert!(!covered(ceiling, unknown), "{ceiling} {unknown}");
                assert!(capped(unknown, ceiling).is_none() && capped(ceiling, unknown).is_none());
            }
        }
    }
}
