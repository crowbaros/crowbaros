//! `software update-everything`: a snapshot, Void's packages, and the Void
//! packages vendor apps need, behind one ask.
//!
//! The caller says which parts there are and names packages. Every act is
//! one the root helper makes, and it alone picks the snapshots that go.

use super::acts::{ResolvedAct, against_the_system};
use super::{Backend, Failure, result_value};
use crate::snapshots;
use crowbar_ipc::root_helper::{
    ActRow, ActWords, AppPackagesPart, AskAct, BatchWords, OutputStream, RootAct, RootErrorCode, RootReply,
    UpdateAnswer, UpdatePart, UpdateRequest, UpdateStep, UpdateStepState, update_snapshot_label,
};
use serde_json::Value;

const FREE_SECONDS_TRIED: u64 = 60;
const SNAPSHOT_SENTENCE: &str =
    "A read-only snapshot of the system files. Your home is not in it. If it cannot be made, nothing is updated.";
const NO_SNAPSHOT_SENTENCE: &str = "No snapshot is taken first, so you cannot go back.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UpdatePlan {
    snapshot: Option<UpdateSnapshot>,
    system: Option<ResolvedAct>,
    apps: Vec<(String, ResolvedAct)>,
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
        let needs_index = std::cell::OnceCell::new();
        let resolve = |act: &RootAct| {
            ResolvedAct::resolve(act, &|| *needs_index.get_or_init(|| backend.needs_xbps_index()))
                .and_then(|act| against_the_system(act, backend))
        };
        Ok(Self {
            snapshot: request.snapshot.then(|| UpdateSnapshot::resolve(backend)).transpose()?,
            system: request
                .system
                .then(|| resolve(&RootAct::software_update()))
                .transpose()?,
            apps: request
                .apps
                .into_iter()
                .map(|app| Ok((app.name, resolve(&RootAct::software_install(&app.packages, None))?)))
                .collect::<Result<_, Failure>>()?,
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
            title: title.into(),
            acts,
        })
    }

    pub(super) fn run(
        &self,
        caller_closed: &dyn Fn() -> bool,
        backend: &dyn Backend,
        emit: &mut dyn FnMut(RootReply),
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
        answer.restart = backend.restart_reasons();
        let outcome = outcome(&answer);
        match result_value(&answer) {
            Ok(result) => (RootReply::Ok { result }, outcome),
            Err((code, message)) => (RootReply::Error { code, message }, format!("error:{}", code.as_str())),
        }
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
    format!("ok{system}{apps}")
}

fn run_part(
    act: &ResolvedAct,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit: &mut dyn FnMut(RootReply),
) -> Option<String> {
    backend
        .run_resolved_act(act, caller_closed, &mut |stream, text| {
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
