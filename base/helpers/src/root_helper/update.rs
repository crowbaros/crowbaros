//! `software update-everything`: a snapshot, Void's packages, the Void
//! packages vendor apps need, and a clean-up, behind one ask.
//!
//! The caller says which parts there are and names packages. Every act is
//! one the root helper makes, and it alone picks the snapshots, kernels and
//! packages that go.

use super::acts::{ResolvedAct, Resolver, refuse_while_a_restore_waits};
use super::clean_up::Leftovers;
use super::{Backend, Failure, result_value};
use crate::snapshots;
use crowbar_ipc::root_helper::{
    ActRow, ActWords, AppPackagesPart, AskAct, BatchWords, CleanedUp, OutputStream, RestartReason, RootAct,
    RootErrorCode, RootReply, UpdateAnswer, UpdatePart, UpdateRequest, UpdateStep, UpdateStepState,
    update_snapshot_label,
};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) type TakeTurn<'a> = &'a mut dyn FnMut(Vec<RestartReason>, Vec<String>) -> Result<BTreeSet<String>, String>;

const FREE_SECONDS_TRIED: u64 = 60;
const SNAPSHOT_SENTENCE: &str =
    "A read-only snapshot of the system files. Your home is not in it. If it cannot be made, nothing is updated.";
const NO_SNAPSHOT_SENTENCE: &str = "No snapshot is taken first, so you cannot go back.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UpdatePlan {
    snapshot: Option<UpdateSnapshot>,
    system: Option<ResolvedAct>,
    apps: Vec<(String, ResolvedAct)>,
    clean_up: Option<CleanUpPlan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CleanUpPlan {
    keep: BTreeSet<String>,
    goes: Leftovers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UpdateSnapshot {
    label: String,
    then_removes: Vec<String>,
}

impl UpdateSnapshot {
    fn resolve(backend: &dyn Backend) -> Result<Self, Failure> {
        let there = backend.update_snapshots()?;
        let now = backend.unix_now();
        let label = (now..now + FREE_SECONDS_TRIED)
            .map(update_snapshot_label)
            .find(|label| !there.contains(label))
            .ok_or((
                RootErrorCode::Conflict,
                "No label is free for this update's snapshot.".to_string(),
            ))?;
        Ok(Self {
            label,
            then_removes: snapshots::surplus(&there),
        })
    }

    fn words(&self) -> ActWords {
        let mut rows = vec![ActRow::machine("Label", &self.label)];
        if !self.then_removes.is_empty() {
            rows.push(ActRow::machine("Then removes", self.then_removes.join(" ")));
        }
        ActWords {
            title: "Take a snapshot".into(),
            sentence: Some(SNAPSHOT_SENTENCE.into()),
            rows,
        }
    }
}

impl UpdatePlan {
    pub(super) fn resolve(args: &Value, backend: &dyn Backend) -> Result<Self, Failure> {
        let invalid = |message: String| (RootErrorCode::InvalidInput, message);
        let request: UpdateRequest = serde_json::from_value(args.clone())
            .map_err(|e| invalid(format!("Invalid arguments for 'software update-everything': {e}")))?;
        request.check().map_err(invalid)?;
        refuse_while_a_restore_waits(backend)?;
        let resolver = Resolver::for_one_request(backend);
        let sync = (!request.system).then_some(true);
        Ok(Self {
            snapshot: request.snapshot.then(|| UpdateSnapshot::resolve(backend)).transpose()?,
            system: request
                .system
                .then(|| resolver.resolve(&RootAct::software_update()))
                .transpose()?,
            apps: request
                .apps
                .into_iter()
                .map(|app| {
                    let install = RootAct::software_install(&app.packages, sync);
                    Ok((app.name, resolver.resolve(&install)?))
                })
                .collect::<Result<_, Failure>>()?,
            clean_up: request.clean_up.map(|clean_up| {
                let keep = clean_up.keep.into_iter().collect();
                let goes = backend.leftovers(&keep, None);
                CleanUpPlan { keep, goes }
            }),
        })
    }

    pub(super) fn words(&self) -> AskAct {
        let apps = self.apps.iter().map(|(app, act)| {
            let mut words = act.words();
            words.rows.insert(0, ActRow::machine("For", app));
            words
        });
        let mut acts: Vec<ActWords> = self
            .snapshot
            .iter()
            .map(UpdateSnapshot::words)
            .chain(self.system.iter().map(ResolvedAct::words))
            .chain(apps)
            .chain(self.clean_up.iter().map(|clean_up| clean_up.goes.words()))
            .collect();
        if self.snapshot.is_none()
            && let Some(first) = acts.first_mut()
        {
            first.sentence = Some(NO_SNAPSHOT_SENTENCE.into());
        }
        let title = match self.system {
            Some(_) => "Update everything",
            None => "Install packages for apps",
        };
        AskAct::Batch(BatchWords {
            require_person: false,
            title: title.into(),
            acts,
        })
    }

    pub(super) fn run(
        &self,
        caller_closed: &dyn Fn() -> bool,
        backend: &dyn Backend,
        emit: &mut dyn FnMut(RootReply),
        take_turn: TakeTurn<'_>,
    ) -> (RootReply, String) {
        let mut answer = UpdateAnswer::default();
        if let Some(snapshot) = &self.snapshot {
            emit(step(UpdateStep::Snapshot, UpdateStepState::Begins));
            match backend.snapshot_for_update(&snapshot.label, &snapshot.then_removes, &mut |made| {
                emit(RootReply::Step {
                    step: UpdateStep::Snapshot,
                    state: UpdateStepState::Done,
                    app: None,
                    label: Some(made.into()),
                    message: None,
                });
            }) {
                Ok(pruned) => {
                    answer.snapshot = Some(snapshot.label.clone());
                    answer.removed_snapshots = pruned.removed;
                    for problem in pruned.problems {
                        emit(RootReply::Output {
                            stream: OutputStream::Stderr,
                            text: format!("{problem}\n"),
                        });
                    }
                }
                Err((code, message)) => {
                    emit(ended(UpdateStep::Snapshot, None, Some(&message)));
                    return (
                        RootReply::Error { code, message },
                        format!("error:no_snapshot:{}", code.as_str()),
                    );
                }
            }
        }
        if let Some(act) = &self.system {
            if caller_closed() {
                return stopped_before("system");
            }
            emit(step(UpdateStep::System, UpdateStepState::Begins));
            let message = run_part(act, caller_closed, backend, emit);
            emit(ended(UpdateStep::System, None, message.as_deref()));
            answer.system = Some(UpdatePart {
                ok: message.is_none(),
                message,
            });
        }
        for (name, act) in &self.apps {
            if caller_closed() {
                return stopped_before("apps");
            }
            emit(RootReply::Step {
                step: UpdateStep::App,
                state: UpdateStepState::Begins,
                app: Some(name.clone()),
                label: None,
                message: None,
            });
            let message = run_part(act, caller_closed, backend, emit);
            emit(ended(UpdateStep::App, Some(name), message.as_deref()));
            answer.apps.push(AppPackagesPart {
                name: name.clone(),
                ok: message.is_none(),
                message,
            });
        }
        if answer.system.as_ref().is_some_and(|system| system.ok)
            && let Some(clean_up) = &self.clean_up
        {
            let turn = take_turn(backend.restart_reasons(), clean_up.goes.names_of_packages());
            let turn = turn.and_then(|keep| match refuse_while_a_restore_waits(backend) {
                Ok(()) => Ok(keep),
                Err((_, why)) => Err(why),
            });
            answer.clean_up = Some(match turn {
                Ok(_) if caller_closed() => CleanedUp::none("The caller went.".into()),
                Ok(keep) => clean_up.run(&keep, backend, emit),
                Err(why) => {
                    emit(ended(UpdateStep::CleanUp, None, Some(&why)));
                    CleanedUp::none(why)
                }
            });
        }
        answer.restart = backend.restart_reasons();
        let outcome = outcome(&answer);
        match result_value(&answer) {
            Ok(result) => (RootReply::Ok { result }, outcome),
            Err((code, message)) => (RootReply::Error { code, message }, format!("error:{}", code.as_str())),
        }
    }
}

impl CleanUpPlan {
    fn run(&self, keep: &BTreeSet<String>, backend: &dyn Backend, emit: &mut dyn FnMut(RootReply)) -> CleanedUp {
        emit(step(UpdateStep::CleanUp, UpdateStepState::Begins));
        let goes = backend.leftovers(&self.keep.union(keep).cloned().collect(), Some(&self.goes));
        let cleaned = backend.clear_leftovers(&goes, &mut |stream, text| {
            emit(RootReply::Output {
                stream,
                text: text.to_string(),
            });
        });
        let nothing_went = cleaned.kernels.is_empty() && cleaned.packages.is_empty() && cleaned.downloads == 0;
        let failure = nothing_went.then(|| cleaned.problems.first()).flatten();
        emit(ended(UpdateStep::CleanUp, None, failure.map(String::as_str)));
        cleaned
    }
}

fn outcome(answer: &UpdateAnswer) -> String {
    let system_failed = answer.system.as_ref().is_some_and(|system| !system.ok);
    let apps_failed = answer.apps.iter().filter(|app| !app.ok).count();
    let system = if system_failed { ":system_failed" } else { "" };
    let apps = if apps_failed > 0 {
        format!(":apps_failed={apps_failed}")
    } else {
        String::new()
    };
    let left = match &answer.clean_up {
        Some(cleaned) if !cleaned.problems.is_empty() => format!(":clean_up_problems={}", cleaned.problems.len()),
        _ => String::new(),
    };
    format!("ok{system}{apps}{left}")
}

fn run_part(
    act: &ResolvedAct,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit: &mut dyn FnMut(RootReply),
) -> Option<String> {
    act.run(caller_closed, backend, &mut |stream, text| {
        emit(RootReply::Output {
            stream,
            text: text.to_string(),
        });
    })
    .err()
    .map(|(_, message)| message)
}

fn step(step: UpdateStep, state: UpdateStepState) -> RootReply {
    RootReply::Step {
        step,
        state,
        app: None,
        label: None,
        message: None,
    }
}

fn ended(step: UpdateStep, app: Option<&str>, failure: Option<&str>) -> RootReply {
    RootReply::Step {
        step,
        state: match failure {
            Some(_) => UpdateStepState::Failed,
            None => UpdateStepState::Done,
        },
        app: app.map(str::to_string),
        label: None,
        message: failure.map(str::to_string),
    }
}

fn stopped_before(part: &str) -> (RootReply, String) {
    (
        RootReply::Error {
            code: RootErrorCode::Unavailable,
            message: format!("The update stopped before the {part} part: its caller went, and nothing more ran."),
        },
        format!("cancelled:update_stopped_before_{part}"),
    )
}
