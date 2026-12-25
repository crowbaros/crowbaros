use super::delegate_access::{fits, same_harness};
use super::thread_access::within;
use super::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, mode_set, thread_updated};
use super::{HarnessKey, Service};
use crate::factory;
use crate::handoff::{self, HandoffReason};
use crate::harness::Harness;
use crate::log::Log;
use crate::store::SideLink;
pub(super) use crowbar_protocol::lever::is_known_mode as known;
use crowbar_protocol::lever::{
    AccessMode, DelegateAccess, ErrorCode, HarnessInstanceConfig, Review, WriteScope, canonical_mode_name,
};
use std::borrow::Cow;

const CANNOT_DELEGATE: &str = "Side can’t give work to other threads or launch one. Ask for that in the parent thread.";

const CHILD_CANNOT_REACH: &str = "A child can’t start independent threads, message other threads or change the project. Report what remains so the parent can decide.";

const FORMER_CHILD_CANNOT_REACH: &str = "This thread began as a child, so it can’t start independent threads, message other threads or change the project. Start a new thread for that.";

const READS: &str = "This read-only session can’t give work to other threads. Report what remains.";

const NOT_COMPARED: &str = "Lever can’t compare this child’s access with its parent’s now. Choose the parent’s access again or make this thread independent.";
const SIDE_NOT_COMPARED: &str = "Lever can’t compare this Side’s access with its parent’s now. Choose the parent’s access again or make this Side independent.";

const LONGEST_CHAIN: usize = 64;

const OVER_PARENT: &str =
    "Side can’t have more access than its parent. Change the parent’s access first or make this Side independent.";
const CHILD_OVER_PARENT: &str = "This child can’t have more access than its parent. Change the parent’s access first or make this thread independent.";
pub(super) const NOT_DELIVERED: &str = "The message to the parent wasn’t delivered because the parent or its access changed first. Ask again if it’s still needed.";
const STAYS_WITH_PARENT: &str = "Side stays in its parent’s folder and harness. Make it independent to change them.";
const CHILD_STAYS: &str = "This child stays in its folder and harness. Make it independent to change them.";

const CHILD_ASKS_OTHERWISE: &str = "This child’s mode and its parent’s differ in when they ask you, so Lever can’t keep to both. Change one of the modes or make this thread independent.";
const SIDE_ASKS_OTHERWISE: &str = "This Side’s mode and its parent’s differ in when they ask you, so Lever can’t keep to both. Change one of the modes or make this Side independent.";

fn last_level(levels: u8) -> String {
    if levels == 1 {
        "Lever Settings allow 1 level of delegates, so a delegate can’t give work to others. Do the work here or report what remains.".into()
    } else {
        format!(
            "Lever Settings allow {levels} levels of delegates and this thread is at the last one. Do the work here or report what remains."
        )
    }
}

fn storage(err: String) -> RequestOutcome {
    error_outcome(ErrorCode::StorageError, &err)
}

fn not_compared(link: &SideLink) -> &'static str {
    if link.delegate { NOT_COMPARED } else { SIDE_NOT_COMPARED }
}

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

pub(super) fn limited(mode: &str, ceiling: &str) -> Option<String> {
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

fn keeps_to_both(own: &str, held: String, delegate: bool) -> Option<String> {
    let never_asked = || AccessMode::parse(own).is_some_and(|own| own.review == Review::Never);
    (within(&held, own) || !delegate && never_asked()).then_some(held)
}

fn reads_and_asks(mode: &str) -> String {
    match AccessMode::parse(mode) {
        Some(access) if access.writes == WriteScope::ReadOnly => mode.to_owned(),
        Some(access) => AccessMode {
            writes: WriteScope::ReadOnly,
            review: match access.review {
                Review::Never => Review::OnRequest,
                asks => asks,
            },
            automatic: false,
            network: false,
            exclude_tmp: false,
            exclude_tmpdir: false,
        }
        .id(),
        None if mode == "plan" => mode.to_owned(),
        None => "ask-first".into(),
    }
}

fn while_planning(mode: &str) -> String {
    AccessMode::parse(mode).map_or_else(|| "plan".to_owned(), |mode| mode.while_planning().id())
}

impl Service {
    pub(super) fn may_have_delegates(&self, thread: &str) -> bool {
        let record = self.recorded();
        matches!(record.side_parent(thread), Ok(None))
            && matches!(self.read_only_side(thread), Ok(None))
            && match record.read_only_thread(thread) {
                Ok(limited) => limited.is_none_or(|(link, _)| link.can_delegate),
                Err(_) => false,
            }
    }

    pub(super) fn may_delegate(&self, thread: &str) -> bool {
        let level = self.recorded().level(thread);
        self.may_have_delegates(thread) && level.is_ok_and(|level| level < self.branch_limits().levels)
    }

    pub(super) fn began_as_delegate(&self, thread: &str) -> bool {
        !matches!(self.recorded().task_parent(thread), Ok(None))
    }

    pub(super) fn cannot_delegate(&self, thread: &str) -> Cow<'static, str> {
        let level = match self.recorded().task_parent(thread) {
            Ok(None) => return CANNOT_DELEGATE.into(),
            Ok(Some(_)) if !self.may_have_delegates(thread) => return READS.into(),
            Ok(Some(_)) => self.recorded().level(thread),
            Err(err) => Err(err),
        };
        match level {
            Ok(_) => last_level(self.branch_limits().levels).into(),
            Err(err) => err.into(),
        }
    }

    pub(super) fn cannot_reach(&self, thread: &str) -> &'static str {
        match self.recorded().task_parent(thread) {
            Ok(None) => CANNOT_DELEGATE,
            Ok(Some(parent)) if parent.independent => FORMER_CHILD_CANNOT_REACH,
            Ok(Some(_)) | Err(_) => CHILD_CANNOT_REACH,
        }
    }

    /// Whether `mode` stays within `ceiling`. A child doing work can use
    /// another harness than its parent, whose modes mean something else. Only
    /// Full access covers those.
    fn within_parent(&self, link: &SideLink, mode: &str, ceiling: &str) -> bool {
        if !link.delegate {
            return within(mode, ceiling);
        }
        let Some(parent) = self.parent_instance(link) else {
            return false;
        };
        fits(
            parent.kind,
            ceiling,
            self.matches_parent(link, parent),
            DelegateAccess::Parent,
            mode,
        )
    }

    fn parent_instance(&self, link: &SideLink) -> Option<&HarnessInstanceConfig> {
        let parent = self.recorded().meta(&link.parent).ok()??;
        let instance = self.resolve_session_instance(&parent)?;
        self.instance_config(&instance)
    }

    /// The mode that limits a child now. A parent waiting to move still has its
    /// earlier session, so a wider mode chosen for the move does not count yet.
    fn parent_mode<'a>(&self, link: &'a SideLink) -> Option<&'a String> {
        let chosen = link.parent_mode.as_ref()?;
        Some(
            link.before_move
                .as_ref()
                .filter(|live| !within(chosen, live))
                .unwrap_or(chosen),
        )
    }

    /// The mode a thread keeps when it becomes independent, which its parent's
    /// access limits a last time, also while the parent is archived or works in
    /// another folder. A child that Lever cannot compare with its parent asks
    /// the person first from then on.
    pub(super) fn mode_alone(&self, link: &SideLink) -> String {
        if self.parent_exceeds(link, false) {
            return reads_and_asks(&link.mode);
        }
        match self.held_mode(link) {
            Ok(held) => {
                return keeps_to_both(&link.own_mode, held, link.delegate)
                    .unwrap_or_else(|| reads_and_asks(&link.own_mode));
            }
            Err(_) if !link.delegate => return link.mode.clone(),
            Err(_) => {}
        }
        let ceiling = self
            .parent_mode(link)
            .map_or_else(String::new, |mode| self.access_now(&link.parent, mode));
        if self.within_parent(link, &link.mode, &ceiling) {
            return link.mode.clone();
        }
        self.parent_instance(link)
            .filter(|parent| self.matches_parent(link, parent))
            .and_then(|_| limited(&link.mode, &ceiling))
            .and_then(|held| keeps_to_both(&link.mode, held, link.delegate))
            .unwrap_or_else(|| reads_and_asks(&link.mode))
    }

    fn matches_parent(&self, link: &SideLink, parent: &HarnessInstanceConfig) -> bool {
        self.instance_config(&link.instance)
            .is_some_and(|child| same_harness(parent, child))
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
        let Some(mode) = self.parent_mode(link) else {
            return Err(refused(if link.delegate {
                "The parent thread is gone. Make this thread independent to keep working."
            } else {
                "The parent thread is gone. Make this Side independent to keep working."
            }));
        };
        if link.parent_archived || self.recorded().being_deleted(&link.parent) {
            return Err(refused(if link.delegate {
                "Restore the parent thread or make this thread independent to keep working."
            } else {
                "Restore the parent thread or make this Side independent to keep working."
            }));
        }
        if !link.same_folder {
            return Err(refused(if link.delegate {
                "The parent moved to another folder. Make this thread independent to keep working here."
            } else {
                "The parent moved to another folder. Make this Side independent to keep working here."
            }));
        }
        if self.parent_exceeds(link, true) {
            return Err(refused(not_compared(link)));
        }
        Ok(self.access_now(&link.parent, mode))
    }

    pub(super) fn check_side_choice(
        &self,
        thread: &str,
        instance: Option<&str>,
        mode: Option<&str>,
    ) -> Result<(), (ErrorCode, String)> {
        let link = self.recorded().held_link(thread);
        let link = link.map_err(|err| (ErrorCode::StorageError, err))?;
        let Some(link) = link.filter(|link| !link.independent) else {
            return Ok(());
        };
        let (over, stays) = if link.delegate {
            (CHILD_OVER_PARENT, CHILD_STAYS)
        } else {
            (OVER_PARENT, STAYS_WITH_PARENT)
        };
        if instance.is_some_and(|id| link.instance != id) {
            return Err((ErrorCode::Refused, stays.into()));
        }
        let Some(mode) = mode else {
            return Ok(());
        };
        let ceiling = self.side_ceiling(&link).map_err(|outcome| {
            let reason = outcome.reply.as_ref().and_then(|reply| reply.refusal_message());
            (ErrorCode::Refused, reason.unwrap_or(over).to_owned())
        })?;
        if self.within_parent(&link, mode, &ceiling) {
            Ok(())
        } else {
            Err((ErrorCode::InvalidMode, over.into()))
        }
    }

    pub(super) fn check_side_folder(&self, thread: &str) -> Result<(), (ErrorCode, String)> {
        match self.recorded().held_link(thread) {
            Ok(None) => Ok(()),
            Ok(Some(link)) if link.delegate => Err((ErrorCode::Refused, CHILD_STAYS.into())),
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
        keeps_to_both(&link.own_mode, self.held_mode(link)?, link.delegate).ok_or_else(|| {
            refused(if link.delegate {
                CHILD_ASKS_OTHERWISE
            } else {
                SIDE_ASKS_OTHERWISE
            })
        })
    }

    pub(super) fn held_mode(&self, link: &SideLink) -> Result<String, RequestOutcome> {
        let ceiling = self.side_ceiling(link)?;
        if self.within_parent(link, &link.own_mode, &ceiling) {
            return Ok(link.own_mode.clone());
        }
        let comparable = !link.delegate
            || self
                .parent_instance(link)
                .is_some_and(|parent| self.matches_parent(link, parent));
        comparable
            .then(|| limited(&link.own_mode, &ceiling))
            .flatten()
            .ok_or_else(|| refused(not_compared(link)))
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

    pub(super) fn keep_idle_side(&mut self, link: &SideLink, log: &mut Log) -> (bool, Vec<Broadcast>) {
        let Ok(mode) = self.side_mode(link) else {
            return Default::default();
        };
        let key = HarnessKey::Thread(link.side.clone());
        let open = self
            .thread_harness(&link.side)
            .and_then(|harness| harness.session_current_mode(harness.session_for_thread(&link.side)?));
        let differs = open.is_some_and(|open| open != mode);
        let works = self.thread_busy(&link.side) || self.slot_has_active_work(&key);
        if differs && works && !self.over_parent(link, std::slice::from_ref(&link.mode)) {
            return Default::default();
        }
        let Ok(changed) = self.keep_side_mode(link) else {
            return Default::default();
        };
        if !differs || works {
            return (changed.is_some(), Vec::new());
        }
        let why = if link.delegate {
            "to keep the child within its parent’s access"
        } else {
            "to give Side its own access again"
        };
        self.stop_harness_slot(&key, why, log);
        (changed.is_some(), self.recover_recorded_thread(&link.side, log))
    }

    pub(super) fn over_parent(&self, link: &SideLink, modes: &[String]) -> bool {
        self.over_own_parent(link, modes) || !modes.is_empty() && link.works_beside() && self.parent_exceeds(link, true)
    }

    fn parent_exceeds(&self, link: &SideLink, in_folder: bool) -> bool {
        let record = self.recorded();
        let mut parent = link.parent.clone();
        for _ in 0..LONGEST_CHAIN {
            match record.held_link(&parent) {
                Ok(Some(above)) if above.works_beside() => {
                    let mode = std::slice::from_ref(&above.mode);
                    if in_folder && self.over_own_parent(&above, mode) || self.more_than_parent(&above, mode) {
                        return true;
                    }
                    parent = above.parent;
                }
                Ok(_) => return false,
                Err(_) => return true,
            }
        }
        true
    }

    pub(super) fn stands_under_parents(&self, thread: &str) -> Result<bool, String> {
        let record = self.recorded();
        if let Some(link) = record.delegate_link(thread)?
            && self.over_parent(&link, std::slice::from_ref(&link.mode))
        {
            return Ok(false);
        }
        self.parents_available(thread)
    }

    pub(super) fn parents_available(&self, thread: &str) -> Result<bool, String> {
        let record = self.recorded();
        let above = record.threads_above(thread)?;
        if above.is_empty() {
            return Ok(true);
        }
        let folder = |thread: &str| Ok::<_, String>(record.meta(thread)?.map(|meta| meta.cwd));
        let Some(cwd) = folder(thread)? else { return Ok(false) };
        for parent in above {
            if record.archived(&parent)?
                || record.being_deleted(&parent)
                || record.stop_pending(Some(&parent))
                || folder(&parent)?.as_ref() != Some(&cwd)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn over_own_parent(&self, link: &SideLink, modes: &[String]) -> bool {
        link.works_beside() && link.parent_mode.is_some() && !link.same_folder && !modes.is_empty()
            || self.more_than_parent(link, modes)
    }

    fn more_than_parent(&self, link: &SideLink, modes: &[String]) -> bool {
        let Some(mode) = self.parent_mode(link).filter(|_| link.works_beside()) else {
            return false;
        };
        let ceiling = self.access_now(&link.parent, mode);
        modes.iter().any(|mode| !self.within_parent(link, mode, &ceiling))
    }

    pub(super) fn side_exceeds_parent(&self, thread: &str, mode: &str) -> bool {
        let link = self.recorded().held_link(thread).ok().flatten();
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
                .is_some_and(|key| factory::private_limited_store(&key)),
            Err(err) => return storage(err),
        };
        match self.record().release_side(side, mode, !private) {
            Ok(true) => {}
            Ok(false) => return refused("This Side changed. Check its access and try again."),
            Err(err) => return storage(err),
        }
        self.stop_harness_slot(&HarnessKey::Thread(side.to_owned()), "to change the Side’s access", log);
        if private && let Err(err) = self.recorded().remove_limited_home(side) {
            let _ = log.write(
                crate::log::Event::Error,
                &format!("could not remove the private session folder of {side}: {err}"),
            );
        }
        mode_set(side, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::super::thread_access::within;
    use super::{keeps_to_both, known, limited, reads_and_asks, while_planning};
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
    fn a_thread_never_stops_asking_because_its_parent_changed() {
        let modes = modes();
        for own in &modes {
            let never_asked = AccessMode::parse(own).is_some_and(|mode| mode.review == Review::Never);
            let same_words = |other: &&String| AccessMode::parse(other).is_some() == AccessMode::parse(own).is_some();
            for ceiling in modes.iter().filter(same_words) {
                let held = limited(own, ceiling).unwrap();
                let common = modes.iter().any(|mode| within(mode, own) && within(mode, ceiling));
                let child = keeps_to_both(own, held.clone(), true);
                assert_eq!(child.is_some(), common, "{own} {ceiling} {child:?}");
                assert!(child.is_none_or(|mode| within(&mode, own) && within(&mode, ceiling)));
                let side = keeps_to_both(own, held, false);
                assert_eq!(side.is_some(), common || never_asked, "{own} {ceiling} {side:?}");
                assert!(side.is_none_or(|mode| within(&mode, ceiling)), "{own} {ceiling}");
            }
            let alone = reads_and_asks(own);
            let reads = AccessMode::parse(&alone).is_none_or(|mode| mode.writes == WriteScope::ReadOnly);
            assert!(known(&alone) && reads, "{own} {alone}");
            assert!(never_asked || within(&alone, own), "{own} {alone}");
        }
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
