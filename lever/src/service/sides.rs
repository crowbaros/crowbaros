use super::delegate_access::{Giver, Unreviewed, same_harness};
use super::thread_access::within;
use super::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, thread_updated};
use super::{HarnessKey, Service};
use crate::handoff::{self, HandoffReason};
use crate::harness::Harness;
use crate::log::Log;
use crate::store::SideLink;
pub(super) use crowbar_protocol::lever::is_known_mode as known;
use crowbar_protocol::lever::{
    AccessMode, DelegateAccess, ErrorCode, HarnessInstanceConfig, Review, WriteScope, canonical_mode_name,
};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Trouble {
    Gone,
    Archived,
    Elsewhere,
    MoreAccess,
}

impl Trouble {
    fn above(self, link: &SideLink) -> &'static str {
        match (self, link.delegate) {
            (Self::Gone, true) => "A thread above this one is gone. Make this thread independent to keep working.",
            (Self::Gone, false) => "A thread above this one is gone. Make this Side independent to keep working.",
            (Self::Archived, true) => {
                "Restore the archived thread above this one or make this thread independent to keep working."
            }
            (Self::Archived, false) => {
                "Restore the archived thread above this one or make this Side independent to keep working."
            }
            (Self::Elsewhere, true) => {
                "A thread above this one moved to another folder. Make this thread independent to keep working here."
            }
            (Self::Elsewhere, false) => {
                "A thread above this one moved to another folder. Make this Side independent to keep working here."
            }
            (Self::MoreAccess, _) => not_compared(link),
        }
    }
}

pub(super) type Troubles = BTreeSet<Trouble>;

#[derive(Default)]
pub(super) struct Judged {
    links: HashMap<String, SideLink>,
    troubles: HashMap<String, Troubles>,
}

impl Judged {
    pub(super) fn remember(&mut self, link: SideLink) {
        self.links.insert(link.side.clone(), link);
    }
}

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

fn access_in(mode: &str, planning: bool) -> String {
    if planning && known(mode) {
        while_planning(mode)
    } else {
        mode.to_owned()
    }
}

fn while_planning(mode: &str) -> String {
    AccessMode::parse(mode).map_or_else(|| "plan".to_owned(), |mode| mode.while_planning().id())
}

impl Service {
    pub(super) fn may_have_delegates(&self, thread: &str) -> bool {
        let record = self.recorded();
        matches!(record.side_parent(thread), Ok(None))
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

    pub(super) fn unreviewed(&self, thread: &str, mode: &str) -> Result<Unreviewed, String> {
        let record = self.recorded();
        if crate::factory::is_auto(mode) && record.allows_unreviewed(thread)? {
            return Ok(Unreviewed::Allowed);
        }
        if super::thread_access::acts_freely(mode) && record.received_unreviewed(thread)? {
            return Ok(Unreviewed::CannotPassOn);
        }
        Ok(Unreviewed::Ask)
    }

    fn within_parent(&self, link: &SideLink, mode: &str, ceiling: &str) -> bool {
        if !link.delegate {
            return within(mode, ceiling);
        }
        let Some(parent) = self.parent_instance(link) else {
            return false;
        };
        let Some(child) = self.instance_config(&link.instance) else {
            return false;
        };
        let unreviewed = if crate::factory::is_auto(ceiling) && link.parent_allows_unreviewed {
            Unreviewed::Allowed
        } else if super::thread_access::acts_freely(ceiling) && link.parent_received_unreviewed {
            Unreviewed::CannotPassOn
        } else {
            Unreviewed::Ask
        };
        Giver {
            kind: parent.kind,
            mode: ceiling,
            limited: None,
            unreviewed,
        }
        .covers(same_harness(parent, child), child.kind, DelegateAccess::Parent, mode)
    }

    fn parent_instance(&self, link: &SideLink) -> Option<&HarnessInstanceConfig> {
        if let Some(session) = &link.parent_session {
            return self.instance_config(session);
        }
        let parent = self.recorded().meta(&link.parent).ok()??;
        self.instance_config(parent.session_owner())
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
        let above = self.troubles_above(link);
        if above.contains(&Trouble::MoreAccess) {
            return reads_and_asks(&link.mode);
        }
        match self.held_mode(link, &above) {
            Ok(held) => {
                return keeps_to_both(&link.own_mode, held, link.delegate)
                    .unwrap_or_else(|| reads_and_asks(&link.own_mode));
            }
            Err(_) if !link.delegate => return link.mode.clone(),
            Err(_) => {}
        }
        let ceiling = self
            .parent_mode(link)
            .map_or_else(String::new, |mode| self.ceiling(link, mode));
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
        let planning = self.thread_harness(thread).and_then(Harness::planning);
        access_in(
            mode,
            planning.unwrap_or_else(|| self.recorded().planning(thread).unwrap_or(true)),
        )
    }

    fn ceiling(&self, link: &SideLink, mode: &str) -> String {
        let planning = self.thread_harness(&link.parent).and_then(Harness::planning);
        access_in(mode, planning.unwrap_or(link.parent_plans))
    }

    fn side_ceiling(&self, link: &SideLink, above: &Troubles) -> Result<String, RequestOutcome> {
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
        if let Some(trouble) = above.first() {
            return Err(refused(trouble.above(link)));
        }
        Ok(self.ceiling(link, mode))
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
        let ceiling = self
            .side_ceiling(&link, &self.troubles_above(&link))
            .map_err(|outcome| {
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

    fn side_mode(&self, link: &SideLink, above: &Troubles) -> Result<String, RequestOutcome> {
        if link.independent {
            return Ok(link.own_mode.clone());
        }
        keeps_to_both(&link.own_mode, self.held_mode(link, above)?, link.delegate).ok_or_else(|| {
            refused(if link.delegate {
                CHILD_ASKS_OTHERWISE
            } else {
                SIDE_ASKS_OTHERWISE
            })
        })
    }

    pub(super) fn held_mode(&self, link: &SideLink, above: &Troubles) -> Result<String, RequestOutcome> {
        let ceiling = self.side_ceiling(link, above)?;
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

    pub(super) fn keep_side_mode(
        &mut self,
        link: &SideLink,
        above: &Troubles,
    ) -> Result<Option<String>, RequestOutcome> {
        let mode = self.side_mode(link, above)?;
        if mode == link.mode
            || self.thread_busy(&link.side) && !self.over_parent(link, std::slice::from_ref(&link.mode), above)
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

    pub(super) fn keep_idle_side(
        &mut self,
        link: &SideLink,
        above: &Troubles,
        log: &mut Log,
    ) -> (bool, Vec<Broadcast>) {
        let Ok(mode) = self.side_mode(link, above) else {
            return Default::default();
        };
        let key = HarnessKey::Thread(link.side.clone());
        let open = self
            .thread_harness(&link.side)
            .and_then(|harness| harness.session_current_mode(harness.session_for_thread(&link.side)?));
        let differs = open.is_some_and(|open| open != mode);
        let works = self.thread_busy(&link.side) || self.slot_has_active_work(&key);
        if differs && works && !self.over_parent(link, std::slice::from_ref(&link.mode), above) {
            return Default::default();
        }
        let Ok(changed) = self.keep_side_mode(link, above) else {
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

    pub(super) fn over_parent(&self, link: &SideLink, modes: &[String], above: &Troubles) -> bool {
        let held = [Trouble::Elsewhere, Trouble::MoreAccess];
        self.over_own_parent(link, modes)
            || !modes.is_empty() && !link.independent && held.iter().any(|trouble| above.contains(trouble))
    }

    pub(super) fn troubles_above(&self, link: &SideLink) -> Troubles {
        self.troubles_from(&link.parent, &mut Judged::default())
    }

    pub(super) fn troubles_from(&self, thread: &str, judged: &mut Judged) -> Troubles {
        self.read_troubles(thread, judged)
            .unwrap_or_else(|_| [Trouble::MoreAccess].into())
    }

    pub(super) fn check_parent_access(&self, link: &SideLink, modes: &[String]) -> Result<bool, String> {
        let above = self.read_troubles(&link.parent, &mut Judged::default())?;
        Ok(!self.over_parent(link, modes, &above))
    }

    fn read_troubles(&self, thread: &str, judged: &mut Judged) -> Result<Troubles, String> {
        let mut line = Vec::new();
        let mut next = thread.to_owned();
        let mut troubles = loop {
            if let Some(known) = judged.troubles.get(&next) {
                break known.clone();
            }
            if line.len() == LONGEST_CHAIN {
                break [Trouble::MoreAccess].into();
            }
            let link = match judged.links.remove(&next) {
                Some(link) => Some(link),
                None => self.recorded().held_link(&next)?,
            };
            match link {
                Some(link) if !link.independent => {
                    next.clone_from(&link.parent);
                    line.push(link);
                }
                _ => {
                    judged.troubles.insert(next, Troubles::new());
                    break Troubles::new();
                }
            }
        };
        for link in line.into_iter().rev() {
            troubles.extend(self.troubles_with_parent(&link));
            judged.troubles.insert(link.side, troubles.clone());
        }
        Ok(troubles)
    }

    fn troubles_with_parent(&self, link: &SideLink) -> Troubles {
        if link.parent_mode.is_none() {
            return [Trouble::Gone].into();
        }
        [
            (
                Trouble::Archived,
                link.parent_archived || self.recorded().being_deleted(&link.parent),
            ),
            (Trouble::Elsewhere, !link.same_folder),
            (
                Trouble::MoreAccess,
                self.more_than_parent(link, std::slice::from_ref(&link.mode)),
            ),
        ]
        .into_iter()
        .filter_map(|(trouble, found)| found.then_some(trouble))
        .collect()
    }

    pub(super) fn desktop_side_allowed(&self, thread: &str) -> Result<bool, String> {
        let record = self.recorded();
        let Some(link) = record.side_link(thread)?.filter(|link| !link.independent) else {
            return Ok(true);
        };
        if record.work_stop_pending(&link.parent) {
            return Err("A Stop for the parent is still being saved.".into());
        }
        let mut judged = Judged::default();
        judged.remember(link);
        Ok(self.read_troubles(thread, &mut judged)?.is_empty())
    }

    pub(super) fn stands_under_parents(&self, thread: &str) -> Result<bool, String> {
        let record = self.recorded();
        if let Some(link) = record.delegate_link(thread)?
            && !self.check_parent_access(&link, std::slice::from_ref(&link.mode))?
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
        let mut child = thread.to_owned();
        for parent in above {
            let Some(meta) = record.meta(&parent)? else {
                return Ok(false);
            };
            let source = meta.pending_move.as_ref().and_then(|source| source.mode.as_ref());
            if record.archived(&parent)?
                || record.being_deleted(&parent)
                || record.stop_pending(Some(&parent))
                || !record.in_place(&child)?
                || !known(source.unwrap_or(&meta.mode))
            {
                return Ok(false);
            }
            child = parent;
        }
        Ok(true)
    }

    fn over_own_parent(&self, link: &SideLink, modes: &[String]) -> bool {
        !link.independent && link.parent_mode.is_some() && !link.same_folder && !modes.is_empty()
            || self.more_than_parent(link, modes)
    }

    fn more_than_parent(&self, link: &SideLink, modes: &[String]) -> bool {
        let Some(mode) = self.parent_mode(link).filter(|_| !link.independent) else {
            return false;
        };
        let ceiling = self.ceiling(link, mode);
        modes.iter().any(|mode| !self.within_parent(link, mode, &ceiling))
    }

    pub(super) fn side_exceeds_parent(&self, thread: &str, mode: &str) -> bool {
        let link = self.recorded().held_link(thread).ok().flatten();
        link.is_some_and(|link| self.over_parent(&link, &[mode.to_owned()], &self.troubles_above(&link)))
    }

    pub(super) fn side_guide(&self, side: &str) -> Option<String> {
        let link = self.recorded().side_link(side).ok()?.filter(|link| !link.independent)?;
        let messages = self.instance_config(&link.instance).is_some_and(|instance| {
            [side, &link.parent]
                .iter()
                .all(|thread| self.callers_unknown(Some(thread), instance).is_none())
        });
        let in_copy = self.recorded().shared_copy(side).is_ok_and(|copy| copy.is_some());
        Some(handoff::side_guide(&link.parent, messages, in_copy))
    }

    pub(super) fn side_handoff(&self, side: &str, turn: u64) -> Option<String> {
        let history = self.recorded().side_history_for(side).ok()?.or_else(|| {
            let attachments = self.recorded().attachments_dir(side);
            let record = self.recorded().history_for_handoff(side).ok().flatten()?;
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
}

#[cfg(test)]
mod tests {
    use super::super::thread_access::within;
    use super::{Service, keeps_to_both, known, limited, reads_and_asks, while_planning};
    use crate::store::Store;
    use crowbar_protocol::lever::{AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS, Review, WriteScope};
    use std::time::Duration;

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
    fn work_has_its_parents_while_every_thread_above_is_where_it_gave_the_work() {
        const LINE: [(&str, &str, Option<&str>); 5] = [
            ("top", "/work", None),
            ("own", "/copies/one", Some("one")),
            ("shares", "/copies/one", None),
            ("further", "/copies/two", Some("two")),
            ("reads", "/copies/two", None),
        ];
        let dir = std::env::temp_dir().join(format!("crowbar-lever-parents-{}", crate::sys::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lever.sqlite");
        let service = Service::new(
            Store::open(&path, 1).unwrap(),
            None,
            Box::new(crate::factory::ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "INSERT INTO projects(id,name) VALUES ('p','Notes');
             INSERT INTO project_copies(id,project,request_key,request,source_identity,details)
                 VALUES ('one','p','one','{}','1:1','{}'),('two','p','two','{}','1:1','{}');",
        )
        .unwrap();
        for (level, (thread, cwd, copy)) in LINE.iter().enumerate() {
            db.execute(
                "INSERT INTO threads (id,harness_instance,harness_name,title,cwd,copy_id,mode,created_at,updated_at) VALUES (?1,'opencode','OpenCode',?1,?2,?3,'full-access',1,1)",
                rusqlite::params![thread, cwd, copy],
            )
            .unwrap();
            db.execute(
                "INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES (?1,1,'Go on','working',1)",
                [thread],
            )
            .unwrap();
            let Some((parent, given_from, _)) = level.checked_sub(1).map(|above| LINE[above]) else {
                continue;
            };
            db.execute(
                "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
                 VALUES (?1,'folder',?2,1,?1,'hash','collecting',1)",
                [*thread, parent],
            )
            .unwrap();
            db.execute(
                "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn,copy)
                 VALUES (?1,'high',0,1,0,?1,0,'claude-code','example',?2,'full-access',?3,'working',1,?1,1,
                         iif(?4 IS NULL,NULL,json_object('copy_id',?4,'copy_path',?5,'copy_source','/work')))",
                rusqlite::params![
                    thread,
                    given_from,
                    if *thread == "reads" { "commands" } else { "parent" },
                    copy,
                    cwd
                ],
            )
            .unwrap();
        }
        for moved in 0..=LINE.len() {
            if let Some((thread, ..)) = LINE.get(moved) {
                db.execute("UPDATE threads SET cwd='/elsewhere',copy_id=NULL WHERE id=?1", [thread])
                    .unwrap();
            }
            for (level, (thread, ..)) in LINE.iter().enumerate() {
                assert_eq!(
                    service.parents_available(thread).unwrap(),
                    level == 0 || level < moved,
                    "{thread} after {moved}"
                );
            }
            if let Some((thread, cwd, copy)) = LINE.get(moved) {
                db.execute(
                    "UPDATE threads SET cwd=?2,copy_id=?3 WHERE id=?1",
                    rusqlite::params![thread, cwd, copy],
                )
                .unwrap();
            }
        }
        drop(service);
        std::fs::remove_dir_all(&dir).unwrap();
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
