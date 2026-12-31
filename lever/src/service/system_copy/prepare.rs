use super::{Broadcast, CopyStep, LOST, Log, SAVE_FAILED, Service, State, TaskSystemCopy, UNAVAILABLE};
use crowbar_ipc::root_helper::is_valid_system_copy;
use crowbar_protocol::describe::SYSTEM_COPY_BUSY;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn created(text: &str) -> Option<String> {
    let output: Value = serde_json::from_str(text).ok()?;
    let id = output.get("id")?.as_str()?;
    is_valid_system_copy(id).then(|| id.to_owned())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ownership {
    Missing,
    Verified(String),
}

pub(super) fn owned(text: &str, child: &str, expected: Option<&str>) -> Option<Ownership> {
    let output: Value = serde_json::from_str(text).ok()?;
    let items = output.get("copies")?.as_array()?;
    let mut matches = items.iter().filter(|item| match expected {
        Some(expected) => item["id"] == expected,
        None => item["thread"] == child,
    });
    let Some(item) = matches.next() else {
        return Some(Ownership::Missing);
    };
    let id = item["id"].as_str()?;
    (matches.next().is_none()
        && item["thread"] == child
        && item["delegated"] == true
        && item["in_use"] == false
        && is_valid_system_copy(id))
    .then(|| Ownership::Verified(id.to_owned()))
}

pub(super) fn command_state(text: &str) -> State {
    match serde_json::from_str::<Value>(text) {
        Ok(output) if output["ending"] == "exited" && output["exit_status"] == 0 => State::Ready,
        _ => State::Failed,
    }
}

fn retry_at(step: &CopyStep, reason: &str, now: Instant) -> Option<Instant> {
    let CopyStep::Create(Some(deadline)) = step else {
        return None;
    };
    let next = now + Duration::from_secs(1);
    (reason.strip_prefix("conflict: ") == Some(SYSTEM_COPY_BUSY) && next < *deadline).then_some(next)
}

fn setup_failure(step: &CopyStep, reason: &str) -> crate::harness::Failure {
    use crowbar_protocol::describe::{SYSTEM_COPY_FULL, SYSTEM_COPY_NO_SHARING, SYSTEM_COPY_THREAD_FULL};
    if matches!(step, CopyStep::Create(_))
        && let Some((kind, detail)) = reason.split_once(": ")
    {
        match (kind, detail) {
            ("conflict", SYSTEM_COPY_FULL) => return SYSTEM_COPY_FULL.into(),
            ("conflict", SYSTEM_COPY_THREAD_FULL) => return SYSTEM_COPY_THREAD_FULL.into(),
            ("conflict", SYSTEM_COPY_BUSY) => return SYSTEM_COPY_BUSY.into(),
            ("unavailable", SYSTEM_COPY_NO_SHARING) => return SYSTEM_COPY_NO_SHARING.into(),
            _ => {}
        }
    }
    format!("{reason} No brief was sent. The real system was left alone.").into()
}

impl Service {
    pub(in crate::service) fn prepare_system_copy(&mut self, child: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let Some(mut copy) = self.assigned_system_copy(child, turn) else {
            return self.fail_turn(child, turn, LOST, log);
        };
        if !copy.can_prepare(child) {
            return self.fail_turn(
                child,
                turn,
                "Check the experiment’s files and crowbar system-copy applied. No assignment was sent again.",
                log,
            );
        }
        copy.state = State::Preparing;
        self.begin_copy_session(child);
        let Ok(events) = self.save_copy(child, turn, &mut copy, log) else {
            return self.fail_turn(child, turn, SAVE_FAILED, log);
        };
        let (step, tool) = if copy.id.is_none() && copy.revision == 1 {
            (CopyStep::Create(None), "system_copy_create")
        } else {
            (CopyStep::CheckOwner(copy.id.clone()), "system_copy_list")
        };
        let args = match step {
            CopyStep::Create(_) => json!({"delegated":true}),
            _ => json!({}),
        };
        if let Err(why) = self.start_copy_step(child, turn, step, tool, args, log) {
            return self.fail_turn(child, turn, why, log);
        }
        events
    }

    pub(super) fn after_copy_setup(
        &mut self,
        child: &str,
        turn: u64,
        step: CopyStep,
        copy: &mut TaskSystemCopy,
        result: Result<String, String>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut events = Vec::new();
        let result = match result {
            Ok(text) => text,
            Err(reason) => {
                if let Some(at) = retry_at(&step, &reason, Instant::now()) {
                    self.pending_actions().delay_copy_creation(at);
                    return match self.start_copy_step(
                        child,
                        turn,
                        step,
                        "system_copy_create",
                        json!({"delegated":true}),
                        log,
                    ) {
                        Ok(()) => events,
                        Err(why) => self.fail_turn(child, turn, why, log),
                    };
                }
                copy.state = if reason.starts_with("unavailable:") || matches!(step, CopyStep::Probe) {
                    State::Unavailable
                } else {
                    State::Failed
                };
                let failure = setup_failure(&step, &reason);
                events.extend(self.save_copy(child, turn, copy, log).unwrap_or_default());
                events.extend(self.fail_turn(child, turn, failure, log));
                return events;
            }
        };
        match step {
            CopyStep::Create(_) if let Some(id) = created(&result) => {
                if self
                    .start_copy_step(
                        child,
                        turn,
                        CopyStep::CheckOwner(Some(id)),
                        "system_copy_list",
                        json!({}),
                        log,
                    )
                    .is_ok()
                {
                    return events;
                }
            }
            CopyStep::CheckOwner(expected) => {
                let found = owned(&result, child, expected.as_deref());
                if found == Some(Ownership::Missing)
                    && expected.is_none()
                    && self
                        .start_copy_step(
                            child,
                            turn,
                            CopyStep::Create(None),
                            "system_copy_create",
                            json!({"delegated":true}),
                            log,
                        )
                        .is_ok()
                {
                    return events;
                }
                let Some(Ownership::Verified(id)) = found else {
                    copy.state = if found == Some(Ownership::Missing) && copy.id.is_some() {
                        State::Missing
                    } else {
                        State::Unavailable
                    };
                    events.extend(self.save_copy(child, turn, copy, log).unwrap_or_default());
                    events.extend(self.fail_turn(child, turn, UNAVAILABLE, log));
                    return events;
                };
                copy.id = Some(id.clone());
                let Ok(updated) = self.save_copy(child, turn, copy, log) else {
                    return self.fail_turn(child, turn, SAVE_FAILED, log);
                };
                events.extend(updated);
                if self.copy_check_invalidated(child) {
                    events.extend(self.prepare_system_copy(child, turn, log));
                    return events;
                }
                let args = json!({"id":id,"argv":["/usr/bin/true"],"timeout_seconds":5});
                if self
                    .start_copy_step(child, turn, CopyStep::Probe, "system_copy_run", args, log)
                    .is_ok()
                {
                    return events;
                }
            }
            CopyStep::Probe if command_state(&result) == State::Ready => {
                if self.copy_check_invalidated(child) {
                    return self.prepare_system_copy(child, turn, log);
                }
                copy.state = State::Ready;
                let Ok(updated) = self.save_copy(child, turn, copy, log) else {
                    return self.fail_turn(child, turn, SAVE_FAILED, log);
                };
                self.confirm_copy_isolation(child, copy);
                return updated;
            }
            _ => {}
        }
        copy.state = State::Unavailable;
        events.extend(self.save_copy(child, turn, copy, log).unwrap_or_default());
        events.extend(self.fail_turn(child, turn, UNAVAILABLE, log));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn only_a_busy_store_may_delay_creation_and_only_within_the_action_wait() {
        let now = Instant::now();
        let deadline = now + crowbar_protocol::describe::ACTION_WAIT;
        let create = CopyStep::Create(Some(deadline));
        let busy = format!("conflict: {SYSTEM_COPY_BUSY}");
        let second = Duration::from_secs(1);
        assert_eq!(retry_at(&create, &busy, now), Some(now + second));
        let boundary = deadline.checked_sub(second).unwrap();
        let tick = Duration::from_nanos(1);
        assert_eq!(
            retry_at(&create, &busy, boundary.checked_sub(tick).unwrap()),
            deadline.checked_sub(tick)
        );
        assert_eq!(retry_at(&create, &busy, boundary), None);
        assert_eq!(retry_at(&create, &busy, deadline), None);
        assert_eq!(retry_at(&CopyStep::Create(None), &busy, now), None);
        assert_eq!(retry_at(&CopyStep::Probe, &busy, now), None);
        assert_eq!(retry_at(&create, &format!("{busy} More"), now), None);
        assert_eq!(
            retry_at(&create, &format!("unavailable: {SYSTEM_COPY_BUSY}"), now),
            None
        );
    }

    #[test]
    fn only_known_creation_advice_is_safe_to_show_in_the_parent() {
        use crowbar_protocol::describe::{SYSTEM_COPY_FULL, SYSTEM_COPY_NO_SHARING, SYSTEM_COPY_THREAD_FULL};
        let create = CopyStep::Create(None);
        for (kind, advice) in [
            ("conflict", SYSTEM_COPY_BUSY),
            ("conflict", SYSTEM_COPY_FULL),
            ("conflict", SYSTEM_COPY_THREAD_FULL),
            ("unavailable", SYSTEM_COPY_NO_SHARING),
        ] {
            let reason = format!("{kind}: {advice}");
            let failure = setup_failure(&create, &reason);
            assert!(failure.ours);
            assert_eq!(failure.message, advice);
            assert!(!setup_failure(&CopyStep::Probe, &reason).ours);
            assert!(!setup_failure(&create, &format!("{reason}\nother output")).ours);
        }
    }

    proptest! {
        #[test]
        fn a_restart_requires_exactly_one_idle_copy_with_the_right_id_and_owner(
            rows in proptest::collection::vec((0u8..3, any::<bool>(), any::<bool>(), any::<bool>()), 0..10),
            known in any::<bool>(),
        ) {
            let names = ["c-00000000", "c-11111111", "invalid"];
            let expected = known.then_some(names[0]);
            let items: Vec<_> = rows.iter().map(|&(id, own, busy, delegated)| json!({
                "id":names[id as usize], "thread":if own { "child" } else { "other" }, "in_use":busy, "delegated":delegated,
            })).collect();
            let output = json!({"copies":items}).to_string();
            let candidates = rows.into_iter()
                .filter(|(id, own, _, _)| if known { *id == 0 } else { *own })
                .collect::<Vec<_>>();
            let wanted = match candidates.as_slice() {
                [] => Some(Ownership::Missing),
                [(id @ 0..=1, true, false, true)] => Some(Ownership::Verified(names[*id as usize].into())),
                _ => None,
            };
            prop_assert_eq!(owned(&output,"child",expected), wanted);
        }
    }
}
