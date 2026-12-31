use super::{Log, Service};
use crate::service::wire::{Broadcast, store_failed};
use crowbar_ipc::root_helper::{AppliedFileState, AppliedRecords, AppliedState, is_valid_applied_record};
use crowbar_protocol::lever::SystemCopyApplication;
use crowbar_protocol::lever::{SystemCopyState as State, TaskSystemCopy};

#[derive(Default)]
pub(super) struct Recovery {
    pub(super) events: Vec<Broadcast>,
    pub(super) pending: Option<String>,
    pub(super) writing: bool,
}

fn reconcile(copy: &mut TaskSystemCopy, records: &AppliedRecords) -> Option<AppliedState> {
    let id = copy
        .pending_record
        .as_deref()
        .filter(|id| is_valid_applied_record(id))?;
    let mut matching = records.records.iter().filter(|record| record.record == id);
    let record = matching.next()?;
    if matching.next().is_some()
        || record.thread.is_none()
        || record.thread != copy.owner
        || record.undoes.is_some()
        || record.files.is_empty()
        || record.state != AppliedState::of(record.files.iter().map(|file| file.state))
    {
        return None;
    }
    let mut files = record.files.iter().collect::<Vec<_>>();
    files.sort_by_key(|file| &file.path);
    if !files.iter().map(|file| &file.path).eq(&copy.selected) {
        return None;
    }
    let mut applied = SystemCopyApplication {
        record: id.into(),
        ..SystemCopyApplication::default()
    };
    for file in files {
        let group = match file.state {
            AppliedFileState::Waiting => continue,
            AppliedFileState::Applied => &mut applied.changed,
            AppliedFileState::NotApplied => &mut applied.unchanged,
            AppliedFileState::Undone => &mut applied.undone,
            AppliedFileState::ChangedSince => &mut applied.changed_since,
        };
        group.push(file.path.clone());
    }
    copy.state = match record.state {
        AppliedState::Applying => return Some(record.state),
        AppliedState::Applied => State::Applied,
        AppliedState::Partial => State::Partial,
        _ if !applied.changed_since.is_empty() => State::ChangedSince,
        AppliedState::NotApplied => State::NotApplied,
        AppliedState::Undone => State::Undone,
    };
    copy.applied.push(applied);
    copy.pending_record = None;
    Some(record.state)
}

impl Service {
    pub(super) fn recover_system_applications(&mut self, records: Option<&AppliedRecords>, log: &mut Log) -> Recovery {
        let mut recovery = Recovery::default();
        let tasks = match self.recorded().interrupted_system_copies() {
            Ok(tasks) => tasks,
            Err(error) => {
                store_failed(log, &error);
                return recovery;
            }
        };
        for (parent, mut task) in tasks {
            let Some(copy) = task.system_copy.as_mut() else {
                continue;
            };
            let Some(owner) = copy.owner.clone() else { continue };
            if self.has_root_ask(&owner) {
                continue;
            }
            let state = records.and_then(|records| reconcile(copy, records));
            if matches!(state, None | Some(AppliedState::Applying)) {
                if copy.pending_record.is_some() {
                    recovery.pending = Some(owner);
                    recovery.writing |= state == Some(AppliedState::Applying);
                }
                if copy.state == State::Interrupted {
                    continue;
                }
                copy.state = State::Interrupted;
            }
            match self.record().record_system_recovery(parent, task) {
                Ok(updates) => recovery.events.extend(updates),
                Err(error) => {
                    store_failed(log, &error);
                }
            }
        }
        recovery
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::root_helper::{AppliedFile, AppliedRecord, MAX_APPLIED_FILES};
    use proptest::prelude::*;

    fn application(states: &[AppliedFileState]) -> (TaskSystemCopy, AppliedRecord) {
        let files: Vec<_> = states
            .iter()
            .enumerate()
            .map(|(i, &state)| AppliedFile {
                path: format!("/etc/test-{i:02}"),
                state,
            })
            .collect();
        let copy = TaskSystemCopy {
            state: State::Interrupted,
            pending_record: Some("a-1a2b3c4d".into()),
            owner: Some("child".into()),
            selected: files.iter().map(|f| f.path.clone()).collect(),
            ..TaskSystemCopy::default()
        };
        let record = AppliedRecord {
            record: "a-1a2b3c4d".into(),
            created: 1,
            thread: copy.owner.clone(),
            undoes: None,
            state: AppliedState::of(states.iter().copied()),
            files,
        };
        (copy, record)
    }

    proptest! {
        #[test]
        fn the_matching_journal_entry_partitions_every_selected_file_once(
            states in proptest::collection::vec(prop_oneof![
                Just(AppliedFileState::Applied), Just(AppliedFileState::NotApplied),
                Just(AppliedFileState::Undone), Just(AppliedFileState::ChangedSince),
            ], 1..=MAX_APPLIED_FILES),
            shift in any::<usize>(),
        ) {
            let (mut copy, mut record) = application(&states);
            record.files.rotate_left(shift % states.len());
            let records = AppliedRecords { records: vec![record] };
            prop_assert!(reconcile(&mut copy, &records).is_some());
            prop_assert!(copy.pending_record.is_none());
            prop_assert!(reconcile(&mut copy, &records).is_none());
            prop_assert_eq!(copy.applied.len(), 1);
            let result = &copy.applied[0];
            prop_assert_eq!(&result.record, "a-1a2b3c4d");
            for (paths, expected) in [
                (&result.changed, AppliedFileState::Applied),
                (&result.unchanged, AppliedFileState::NotApplied),
                (&result.undone, AppliedFileState::Undone),
                (&result.changed_since, AppliedFileState::ChangedSince),
            ] {
                let matching = copy.selected.iter().zip(&states)
                    .filter_map(|(path, &state)| (state == expected).then_some(path));
                prop_assert!(paths.iter().eq(matching));
            }
        }
    }

    #[test]
    fn a_matching_record_still_being_written_keeps_the_whole_selection_pending() {
        let (copy, mut record) = application(&[AppliedFileState::Applied, AppliedFileState::Waiting]);
        let mut pending = copy.clone();
        let records = AppliedRecords {
            records: vec![record.clone()],
        };
        assert_eq!(reconcile(&mut pending, &records), Some(AppliedState::Applying));
        assert_eq!(pending, copy);
        record.thread = Some("other".into());
        assert_eq!(reconcile(&mut pending, &AppliedRecords { records: vec![record] }), None);
        assert_eq!(pending, copy);
    }

    #[test]
    fn recovery_requires_one_complete_application_by_the_owner_for_exactly_these_files() {
        let (copy, record) = application(&[AppliedFileState::Applied, AppliedFileState::NotApplied]);
        let reject = |records| {
            let mut attempted = copy.clone();
            assert!(reconcile(&mut attempted, &AppliedRecords { records }).is_none());
            assert_eq!(attempted, copy);
        };
        reject(vec![]);
        reject(vec![record.clone(), record.clone()]);
        for alter in [
            |r: &mut AppliedRecord| r.thread = None,
            |r: &mut AppliedRecord| r.thread = Some("other".into()),
            |r: &mut AppliedRecord| r.record = "a-abcdefgh".into(),
            |r: &mut AppliedRecord| r.undoes = Some("a-abcdefgh".into()),
            |r: &mut AppliedRecord| r.files.truncate(1),
            |r: &mut AppliedRecord| r.files[0].path = r.files[1].path.clone(),
            |r: &mut AppliedRecord| r.files[0].path = "/etc/another".into(),
            |r: &mut AppliedRecord| r.state = AppliedState::Applied,
            |r: &mut AppliedRecord| r.files[1].state = AppliedFileState::Waiting,
        ] {
            let mut changed = record.clone();
            alter(&mut changed);
            reject(vec![changed]);
        }
    }
}
