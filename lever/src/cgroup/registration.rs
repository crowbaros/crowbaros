use super::CgroupManager;
use crate::sys;
use std::io;
use std::sync::Arc;

impl CgroupManager {
    pub(crate) fn remember_group(&mut self, group: (u32, u64), handle: Option<Arc<sys::GroupHandle>>) {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.group_handles.entry(group)
            && let Some(handle) = handle.or_else(|| sys::GroupHandle::capture(group.0, group.1))
        {
            entry.insert(handle);
        }
    }

    pub(super) fn fallback_registrations(&self) -> impl Iterator<Item = ((u32, u64), &String)> {
        self.fallback_groups
            .iter()
            .flat_map(|(thread, groups)| groups.iter().map(move |&group| (group, thread)))
    }

    pub(super) fn registered_groups(&self) -> impl Iterator<Item = ((u32, u64), &String)> {
        let ending = self.ending_groups.iter().map(|(&group, owner)| (group, &owner.thread));
        self.fallback_registrations().chain(ending)
    }

    pub(crate) fn superseded(&self, (pid, started): (u32, u64)) -> bool {
        self.group_expired((pid, started))
            || self.reused_leaders.get(&pid).is_some_and(|&birth| birth > started)
            || self
                .registered_groups()
                .any(|((leader, birth), _)| leader == pid && birth > started)
    }

    pub(crate) fn tracks_fallback(&self, thread: &str, group: (u32, u64)) -> bool {
        self.fallback_groups
            .get(thread)
            .is_some_and(|groups| groups.contains(&group))
    }

    pub(super) fn group_expired(&self, group: (u32, u64)) -> bool {
        self.group_handles
            .get(&group)
            .is_some_and(|handle| matches!(handle.present(), Ok(false)))
    }

    pub(crate) fn group_current(&self, group: (u32, u64)) -> io::Result<bool> {
        sys::GroupHandle::current(self.group_handles.get(&group).map(Arc::as_ref), group)
    }

    fn group_session_matches(&self, member: sys::GroupMember, group: (u32, u64)) -> io::Result<bool> {
        if member.group == group.0
            && self
                .group_handles
                .get(&group)
                .is_some_and(|handle| member.session != handle.session)
        {
            return Ok(false);
        }
        self.group_current(group)
    }

    fn registered_session(&self, member: sys::GroupMember) -> Option<((u32, u64), &String)> {
        if member.session == member.group
            || member.pid == member.group
                && self
                    .registered_groups()
                    .any(|(group, _)| group == (member.pid, member.started))
        {
            return None;
        }
        self.registered_groups().find(|&((pid, birth), _)| {
            pid == member.session
                && birth <= member.started
                && sys::live_session(pid) == Some((pid, birth))
                && !self.group_expired((pid, birth))
        })
    }

    pub(crate) fn member_of(&self, member: sys::GroupMember, group: (u32, u64)) -> io::Result<bool> {
        match self.registered_session(member) {
            Some((owner, _)) => Ok(owner == group),
            None => Ok(member.belongs_to(group)? && self.group_session_matches(member, group)?),
        }
    }

    pub(crate) fn member_including_zombie(&self, pid: u32, group: (u32, u64)) -> bool {
        sys::LiveProcess::including_zombie(pid).is_some_and(|process| {
            self.registered_session(process.member()).map_or_else(
                || {
                    process.in_group_or_child(group)
                        && self.group_session_matches(process.member(), group).unwrap_or(false)
                },
                |(owner, _)| owner == group,
            )
        })
    }

    pub(super) fn fallback_member(&self, pid: u32, group: (u32, u64)) -> bool {
        let Some(process) = sys::LiveProcess::read(pid) else {
            return false;
        };
        if let Some(child) = self.ending_children.get(&(pid, process.started)) {
            return child.group == group;
        }
        process.in_harness(group, |candidate| {
            if let Some((session, _)) = self.registered_session(candidate.member()) {
                return session == group;
            }
            if candidate.group == group.0 {
                return self.group_session_matches(candidate.member(), group).unwrap_or(false);
            }
            !self
                .registered_groups()
                .any(|(id, _)| self.member_of(candidate.member(), id).unwrap_or(true))
        })
    }

    pub(super) fn registered_owner(
        &self,
        member: sys::GroupMember,
        command_thread: Option<&str>,
    ) -> io::Result<Option<&str>> {
        if let Some(child) = self.ending_children.get(&(member.pid, member.started)) {
            return Ok(child.thread.as_deref());
        }
        if let Some((_, thread)) = self.registered_session(member) {
            return Ok(Some(thread));
        }
        for (group, thread) in self.registered_groups() {
            if command_thread != Some(thread.as_str())
                && member.belongs_to(group)?
                && self.group_session_matches(member, group)?
            {
                return Ok(Some(thread));
            }
        }
        Ok(None)
    }
}
