use super::thread_access::within;
use super::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, mode_set, thread_updated};
use super::{HarnessKey, Service};
use crate::factory;
use crate::handoff::{self, HandoffReason};
use crate::harness::Harness;
use crate::log::Log;
use crate::store::SideLink;
use crowbar_protocol::lever::{AccessMode, ErrorCode, canonical_mode_name};

pub(super) const CANNOT_DELEGATE: &str =
    "Side can’t give tasks, reviews or research to other threads or launch one. Ask for that in the parent thread.";

const OVER_PARENT: &str =
    "Side can’t have more access than its parent. Change the parent’s access first or make this Side independent.";
pub(super) const NOT_DELIVERED: &str = "The message to the parent wasn’t delivered because the parent or its access changed first. Ask again if it’s still needed.";
const STAYS_WITH_PARENT: &str = "Side stays in its parent’s folder and harness. Make it independent to change them.";

fn storage(err: String) -> RequestOutcome {
    error_outcome(ErrorCode::StorageError, &err)
}

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

pub(super) fn known(mode: &str) -> bool {
    canonical_mode_name(mode).is_some() || AccessMode::parse(mode).is_some()
}

fn limited(mode: &str, ceiling: &str) -> Option<String> {
    if within(mode, ceiling) {
        return Some(mode.to_owned());
    }
    match (AccessMode::parse(mode), AccessMode::parse(ceiling)) {
        (Some(mode), Some(ceiling)) => Some(mode.limited_to(ceiling).id()),
        (None, None) if within(ceiling, mode) => Some(ceiling.to_owned()),
        (None, None) if canonical_mode_name(mode).is_some() && canonical_mode_name(ceiling).is_some() => {
            Some("ask-first".into())
        }
        _ => None,
    }
}

fn while_planning(mode: &str) -> String {
    AccessMode::parse(mode).map_or_else(|| "plan".to_owned(), |mode| mode.while_planning().id())
}

impl Service {
    pub(super) fn may_delegate(&self, thread: &str) -> bool {
        matches!(self.recorded().side_parent(thread), Ok(None))
    }

    pub(super) fn access_now(&self, thread: &str, mode: &str) -> String {
        let planning = self
            .thread_harness(thread)
            .and_then(Harness::planning)
            .unwrap_or_else(|| self.recorded().planning(thread).unwrap_or(true));
        if planning && known(mode) {
            while_planning(mode)
        } else {
            mode.to_owned()
        }
    }

    fn side_ceiling(&self, link: &SideLink) -> Result<String, RequestOutcome> {
        let Some(mode) = &link.parent_mode else {
            return Err(refused(
                "The parent thread is gone. Make this Side independent to keep working.",
            ));
        };
        if link.parent_archived || self.recorded().being_deleted(&link.parent) {
            return Err(refused(
                "Restore the parent thread or make this Side independent to keep working.",
            ));
        }
        if !link.same_folder {
            return Err(refused(
                "The parent moved to another folder. Make this Side independent to keep working here.",
            ));
        }
        Ok(self.access_now(&link.parent, mode))
    }

    pub(super) fn check_side_choice(
        &self,
        thread: &str,
        instance: Option<&str>,
        mode: Option<&str>,
    ) -> Result<(), (ErrorCode, String)> {
        let link = self.recorded().side_link(thread);
        let link = link.map_err(|err| (ErrorCode::StorageError, err))?;
        let Some(link) = link.filter(|link| !link.independent) else {
            return Ok(());
        };
        if instance.is_some_and(|id| link.instance != id) {
            return Err((ErrorCode::Refused, STAYS_WITH_PARENT.into()));
        }
        let Some(mode) = mode else {
            return Ok(());
        };
        let ceiling = self.side_ceiling(&link).map_err(|outcome| {
            let reason = outcome.reply.as_ref().and_then(|reply| reply.refusal_message());
            (ErrorCode::Refused, reason.unwrap_or(OVER_PARENT).to_owned())
        })?;
        if within(mode, &ceiling) {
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

    pub(super) fn side_mode(&self, link: &SideLink) -> Result<String, RequestOutcome> {
        if !link.works_beside() {
            return Ok(link.own_mode.clone());
        }
        limited(&link.own_mode, &self.side_ceiling(link)?).ok_or_else(|| {
            refused(
                "Lever can’t compare this Side’s access with its parent’s now. Choose the parent’s access again or make this Side independent.",
            )
        })
    }

    pub(super) fn keep_side_mode(&mut self, link: &SideLink) -> Result<Option<String>, RequestOutcome> {
        let mode = self.side_mode(link)?;
        if mode == link.mode
            || self.thread_busy(&link.side) && !self.over_parent(link, std::slice::from_ref(&link.mode))
        {
            return Ok(None);
        }
        self.record()
            .set_side_mode(&link.side, &mode, &link.own_mode)
            .map_err(storage)?;
        self.defer_broadcast(thread_updated(
            &link.side,
            ThreadChange {
                mode: Some(mode.clone()),
                ..ThreadChange::default()
            },
        ));
        Ok(Some(mode))
    }

    pub(super) fn keep_idle_side(&mut self, link: &SideLink, log: &mut Log) -> Vec<Broadcast> {
        let Ok(mode) = self.side_mode(link) else {
            return Vec::new();
        };
        let key = HarnessKey::Thread(link.side.clone());
        let open = self
            .thread_harness(&link.side)
            .and_then(|harness| harness.session_current_mode(harness.session_for_thread(&link.side)?));
        let differs = open.is_some_and(|open| open != mode);
        let works = self.thread_busy(&link.side) || self.slot_has_active_work(&key);
        if differs && works && !self.over_parent(link, std::slice::from_ref(&link.mode)) {
            return Vec::new();
        }
        if self.keep_side_mode(link).is_err() || !differs || works {
            return Vec::new();
        }
        self.stop_harness_slot(&key, "to give Side its own access again", log);
        self.recover_recorded_thread(&link.side, log)
    }

    pub(super) fn over_parent(&self, link: &SideLink, modes: &[String]) -> bool {
        let Some(mode) = link.parent_mode.as_ref().filter(|_| link.works_beside()) else {
            return false;
        };
        let ceiling = self.access_now(&link.parent, mode);
        modes.iter().any(|mode| !link.same_folder || !within(mode, &ceiling))
    }

    pub(super) fn side_exceeds_parent(&self, thread: &str, mode: &str) -> bool {
        let link = self.recorded().side_link(thread).ok().flatten();
        link.is_some_and(|link| self.over_parent(&link, &[mode.to_owned()]))
    }

    pub(super) fn side_guide(&self, side: &str) -> Option<String> {
        let link = self.recorded().side_link(side).ok()?.filter(|link| !link.independent)?;
        let messages = self.instance_config(&link.instance).is_some_and(|instance| {
            [side, &link.parent]
                .iter()
                .all(|thread| self.callers_unknown(Some(thread), instance).is_none())
        });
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
    use super::super::thread_access::within;
    use super::{known, limited, while_planning};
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
    fn side_never_gets_access_outside_its_parents_even_while_the_parent_plans() {
        let modes = modes();
        for parent in &modes {
            assert!(within(&while_planning(parent), parent), "{parent}");
            for ceiling in [parent.clone(), while_planning(parent)] {
                for mode in &modes {
                    let same_kind = AccessMode::parse(mode).is_some() == AccessMode::parse(&ceiling).is_some();
                    let held = limited(mode, &ceiling);
                    assert_eq!(held.is_some(), same_kind, "{mode} {ceiling}");
                    assert_eq!(held.as_ref() == Some(mode), within(mode, &ceiling), "{mode} {ceiling}");
                    if let Some(held) = held {
                        assert!(known(&held) && within(&held, &ceiling), "{mode} {ceiling} {held}");
                    }
                }
                for unknown in [CHOOSE_ACCESS, CONFIGURED_ACCESS, "unknown"] {
                    assert!(
                        !within(unknown, &ceiling) && !within(&ceiling, unknown),
                        "{unknown} {ceiling}"
                    );
                    assert!(limited(unknown, &ceiling).is_none() && limited(&ceiling, unknown).is_none());
                }
            }
        }
    }
}
