use super::{Log, SAVE_FAILED, Service, State, TaskSystemCopy, reply};
use crate::service::wire::RequestOutcome;
use crowbar_ipc::root_helper::{MAX_APPLIED_FILES, RootAct, SystemCopyEdit, applied_path};
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::Instant;

pub(super) fn select(copy: &mut TaskSystemCopy, arguments: &Value) -> Option<String> {
    let digest = arguments.get("digest")?.as_str()?;
    let paths = arguments.get("paths")?.as_array()?;
    let names: BTreeSet<_> = paths.iter().filter_map(Value::as_str).collect();
    if !(1..=MAX_APPLIED_FILES).contains(&paths.len())
        || names.len() != paths.len()
        || names.iter().any(|path| applied_path(path).is_err())
        || digest.len() != 64
        || !digest.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    copy.selected = names.into_iter().map(str::to_owned).collect();
    Some(digest.into())
}

pub(super) fn prepared(copy: &TaskSystemCopy, text: &str) -> Option<RootAct> {
    let act: RootAct = serde_json::from_str(text).ok()?;
    let RootAct::Action { args, .. } = &act else {
        return None;
    };
    let mut edits: Vec<SystemCopyEdit> = serde_json::from_value(args.get("changes")?.clone()).ok()?;
    if edits.is_empty() || RootAct::delegated_system_copy_apply(copy.id.as_deref()?, &edits) != act {
        return None;
    }
    edits.sort_by(|a, b| a.path.cmp(&b.path));
    if !edits.iter().map(|edit| &edit.path).eq(copy.selected.iter()) {
        return None;
    }
    Some(RootAct::delegated_system_copy_apply(copy.id.as_deref()?, &edits))
}

impl Service {
    pub(super) fn ask_to_apply(
        &mut self,
        child: &str,
        turn: u64,
        (peer, since): (u64, Instant),
        copy: &mut TaskSystemCopy,
        text: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(act) = self.selection_for(child).and_then(|_| prepared(copy, text)) else {
            copy.state = State::Failed;
            let mut result = reply(
                false,
                "The prepared files did not match the selection. Nothing was asked for.",
            );
            result.broadcasts = self.save_copy(child, turn, copy, log).unwrap_or_default();
            return result;
        };
        copy.state = State::Asking;
        let Ok(events) = self.save_copy(child, turn, copy, log) else {
            return reply(false, SAVE_FAILED);
        };
        let mut result = self.begin_root_ask(peer, child, turn, vec![act], since, log);
        if result.reply.is_some() {
            copy.state = State::Failed;
            result
                .broadcasts
                .extend(self.save_copy(child, turn, copy, log).unwrap_or_default());
        } else {
            result.broadcasts.extend(events);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::root_helper::SystemCopyFile;
    use proptest::prelude::*;
    use serde_json::json;

    proptest! {
        #[test]
        fn only_the_exact_distinct_selection_is_bound_to_the_copy(
            paths in proptest::collection::vec(0u8..32, 0..=MAX_APPLIED_FILES + 1),
            shift in any::<usize>(),
        ) {
            let paths: Vec<_> = paths.iter().map(|n| format!("/etc/test-{n}")).collect();
            let mut sorted = paths.clone();
            sorted.sort();
            sorted.dedup();
            let mut copy = TaskSystemCopy { id: Some("c-1a2B3c4D".into()), ..TaskSystemCopy::default() };
            let args = json!({"digest":"a".repeat(64),"paths":paths});
            let valid = (1..=MAX_APPLIED_FILES).contains(&paths.len()) && sorted.len() == paths.len();
            prop_assert_eq!(select(&mut copy, &args).is_some(), valid);
            if !valid {
                prop_assert!(copy.selected.is_empty());
                return Ok(());
            }
            prop_assert_eq!(&copy.selected, &sorted);
            let mut edits = sorted.into_iter().map(|path| SystemCopyEdit {
                path,
                before: None,
                after: Some(SystemCopyFile { mode: "0644".into(), text: "test\n".into() }),
            }).collect::<Vec<_>>();
            let expected = RootAct::delegated_system_copy_apply("c-1a2B3c4D", &edits);
            let offset = shift % edits.len();
            edits.rotate_left(offset);
            let prepare = |edits: &[SystemCopyEdit]| {
                prepared(&copy, &serde_json::to_string(&RootAct::delegated_system_copy_apply("c-1a2B3c4D", edits)).unwrap())
            };
            for other in [RootAct::system_copy_apply(&edits), RootAct::delegated_system_copy_apply("c-aBcDefgh", &edits)] {
                prop_assert!(prepared(&copy, &serde_json::to_string(&other).unwrap()).is_none());
            }
            prop_assert_eq!(prepare(&edits), Some(expected));
            prop_assert!(prepare(&edits[1..]).is_none());
            edits[0].path = "/etc/another".into();
            prop_assert!(prepare(&edits).is_none());
            edits.push(edits[0].clone());
            prop_assert!(prepare(&edits).is_none());
        }
    }

    #[test]
    fn no_protected_or_malformed_path_can_be_selected() {
        let mut copy = TaskSystemCopy::default();
        for path in [
            "/tmp/test",
            "/etc/passwd",
            "/etc/../file",
            "/etc/test\nfile",
            "/etc//file",
        ] {
            let args = json!({"digest":"a".repeat(64), "paths":["/etc/motd",path]});
            assert!(select(&mut copy, &args).is_none(), "{path:?}");
            assert!(copy.selected.is_empty());
        }
    }
}
