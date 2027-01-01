use super::super::proposed::{Place, Proposed};
use super::super::wire::RequestOutcome;
use super::super::workspace::label;
use super::copies::Copied;
use super::ordinary::Giving;
use super::place::{Around, AtWork, Member, elsewhere, follows, set_apart};
use super::refusal::Refusal;
use super::{ProjectError, Service, ThreadMeta, storage};
use crate::project::ThreadAtWork;
use crate::store::DelegateGroup;
use crowbar_protocol::lever::{Assignment, CopyOffer, DelegateAccess, DelegateTarget, LaunchCopy, mode_can_write};

const IN_COPIES: &str = "Allow in separate copies";
const IN_THE_PROJECT: &str = "Allow in the project folder";
const IN_THIS_COPY: &str = "Allow in the shared copy";

pub(in crate::service) struct Elsewhere {
    pub(in crate::service) label: &'static str,
    pub(in crate::service) members: Vec<Proposed>,
}

fn could_change_files(target: &DelegateTarget) -> bool {
    target.access == Some(DelegateAccess::Parent) && target.mode.as_deref().is_some_and(mode_can_write)
}

impl Service {
    fn can_copy(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        choice: &Assignment,
    ) -> Result<Option<Copied>, RequestOutcome> {
        match self.copy_ready(thread, parent, (choice, &LaunchCopy::default()), None) {
            Ok(ready) => Ok(Some(ready.copied)),
            Err(ProjectError::Storage(error)) => Err(storage(error)),
            Err(_) => Ok(None),
        }
    }

    fn starts_in_copies(&self, copied: &Copied) -> Result<bool, RequestOutcome> {
        if copied.managed.is_some() {
            return Ok(false);
        }
        let record = self.recorded();
        match record.launch_project(Some(&copied.project), Some(&copied.source.path)) {
            Ok(project) => Ok(project.starts_in_copies()),
            Err(ProjectError::Storage(error)) => Err(storage(error)),
            Err(_) => Ok(false),
        }
    }

    pub(super) fn choose_places(
        &self,
        parent: &ThreadMeta,
        request: &DelegateGroup,
        proposed: &mut [Proposed],
    ) -> Result<(), RequestOutcome> {
        let thread = request.thread.as_str();
        let mut by_default = false;
        let mut members = Vec::new();
        for (choice, member) in request.assignments.iter().zip(&*proposed) {
            let copied = || {
                let Some(copied) = self.can_copy(thread, parent, choice)? else {
                    return Ok(None);
                };
                by_default = by_default || self.starts_in_copies(&copied)?;
                Ok(Some(copied.root().to_owned()))
            };
            members.push(Member::of(choice, member, &parent.cwd, copied)?);
        }
        if !members.iter().any(Member::is_open) {
            return Ok(());
        }
        let record = self.recorded();
        let mut not_counted = record.threads_above(thread).map_err(storage)?;
        not_counted.push(thread.to_owned());
        let at_work = record.threads_writing().map_err(storage)?.into_iter();
        let around = Around {
            by_default,
            not_counted,
            beginning: self.files_of_work_being_prepared().map(str::to_owned).collect(),
            at_work: at_work.map(|other| self.named_for(thread, other)).collect(),
        };
        for (member, apart) in proposed.iter_mut().zip(set_apart(&members, &around)) {
            if let Some(place) = apart {
                member.moved_to(place);
            }
        }
        Ok(())
    }

    fn named_for(&self, thread: &str, other: ThreadAtWork) -> AtWork {
        let record = self.recorded();
        let origin = |thread: &str| record.origin(thread).ok();
        let may_know = record.agent_history_access(thread, &other.thread).is_some()
            || origin(thread).is_some_and(|own| origin(&other.thread) == Some(own));
        AtWork {
            name: if may_know && label(&other.title) {
                format!("“{}”", other.title)
            } else {
                "another thread".into()
            },
            thread: other.thread,
            files: other.files,
        }
    }

    pub(super) fn system_copy_instead(
        &self,
        parent: &ThreadMeta,
        request: &DelegateGroup,
        shown: &[Proposed],
        targets: super::selection::ChosenTargets<'_>,
    ) -> Option<Vec<Proposed>> {
        let [one] = shown else { return None };
        one.writes_in()?;
        let mut moved = one.clone();
        moved.moved_to(Place::SystemCopy);
        let members = self
            .propose_with_targets(
                &self.agent_of(&request.thread),
                parent,
                request,
                Some(&[moved]),
                targets,
            )
            .ok()?;
        (members.first()?.place()? == &Place::SystemCopy).then_some(members)
    }

    pub(super) fn elsewhere(
        &self,
        parent: &ThreadMeta,
        request: &DelegateGroup,
        shown: &[Proposed],
    ) -> Option<Elsewhere> {
        if request.alternatives {
            return None;
        }
        let (movable, places): (Vec<_>, Vec<_>) = shown
            .iter()
            .enumerate()
            .filter(|(at, _)| request.assignments[*at].continue_child.is_none())
            .filter_map(|(at, member)| Some((at, member.writes_in()?.clone())))
            .unzip();
        let mode = self.access_now(&request.thread, &parent.mode);
        let copied = self.copied_folder(&request.thread, parent, &mode, None).ok()?;
        let after: Vec<_> = request.assignments.iter().map(|choice| &*choice.after).collect();
        let places = elsewhere(&places, |index| {
            let at = movable[index];
            let mut later = shown.iter().enumerate();
            if later.any(|(other, member)| member.place().is_some() && follows(&after, other, at)) {
                return None;
            }
            let choice = &request.assignments[at];
            let copied = self.can_copy(&request.thread, parent, choice).ok()??;
            Some(copied.root().to_owned())
        })?;
        let label = match (places.contains(&Place::Folder), copied.managed.is_some()) {
            (false, _) => IN_COPIES,
            (true, false) => IN_THE_PROJECT,
            (true, true) => IN_THIS_COPY,
        };
        let mut members = shown.to_vec();
        for (at, place) in movable.into_iter().zip(places) {
            members[at].moved_to(place);
        }
        Some(Elsewhere { label, members })
    }

    pub(super) fn copy_offer(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        giving: &Giving<'_>,
        targets: &[DelegateTarget],
    ) -> Result<Option<CopyOffer>, RequestOutcome> {
        if !targets.iter().any(could_change_files) {
            return Ok(None);
        }
        match self.copied_folder(thread, parent, &giving.mode, None) {
            Ok(copied) => Ok(Some(CopyOffer {
                available: true,
                why: None,
                source: copied.managed.map(|_| copied.source.path),
            })),
            Err(Refusal::Access(why)) => Ok(Some(CopyOffer {
                available: false,
                why: Some(why),
                source: None,
            })),
            Err(Refusal::Request(outcome)) => Err(outcome),
            Err(_) => Ok(None),
        }
    }
}
