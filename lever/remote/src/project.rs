// SPDX-License-Identifier: MIT

mod attachments;
mod commands;
mod delegation;
mod details;
mod diffs;
mod history;
mod images;
mod pages;
mod records;
mod turns;

use crowbar_protocol::{lever as local, remote::lever as wire};

pub(crate) use commands::commands;
pub(crate) use delegation::{evidence, places, target, task, wait};
pub(crate) use details::{Opened, may_move, suggestion};
pub(crate) use diffs::diff;
pub(crate) use history::{history, point, results};
pub(crate) use images::{Image, image, image_reply, image_turn};
pub(crate) use records::{action, archive_scope, copy, count, note, projects, run};
pub(crate) use turns::{queued_state, turn};

pub(crate) fn instance(harness: &local::HarnessInfo, offer: &local::Offer) -> wire::Instance {
    wire::Instance {
        id: harness.id.clone(),
        name: harness.name.clone(),
        mark: details::mark(harness),
        models: offer
            .models
            .iter()
            .map(|model| wire::Model {
                id: model.id.clone(),
                name: model.label().to_owned(),
                efforts: Vec::new(),
                switches: details::switches(model),
            })
            .collect(),
        modes: offer
            .modes
            .iter()
            .map(|mode| wire::Choice {
                id: mode.id.clone(),
                label: if mode.name.trim().is_empty() {
                    mode.id.clone()
                } else {
                    mode.name.clone()
                },
            })
            .collect(),
    }
}

pub(crate) fn efforts(list: &[local::EffortInfo]) -> Vec<wire::Choice> {
    list.iter()
        .map(|level| wire::Choice {
            id: level.id.clone(),
            label: level.label().to_owned(),
        })
        .collect()
}

pub(crate) fn changes(summary: local::ChangeSummary) -> wire::Changes {
    wire::Changes {
        files: summary.files,
        incomplete: summary.incomplete,
        with_others: summary.with_others,
    }
}

pub(crate) fn file(change: &local::ChangedFile) -> wire::ChangedFile {
    wire::ChangedFile {
        path: change.path.clone(),
        kind: match change.kind {
            local::ChangeKind::Added => wire::ChangeKind::Added,
            local::ChangeKind::Modified => wire::ChangeKind::Modified,
            local::ChangeKind::Deleted => wire::ChangeKind::Deleted,
        },
    }
}

fn question(q: &local::RequestQuestion) -> wire::Question {
    wire::Question {
        id: q.id.clone(),
        prompt: q.prompt.clone(),
        multi_select: q.multi_select,
        options: q
            .options
            .iter()
            .map(|option| wire::Choice {
                id: option.id.clone(),
                label: option.label.clone(),
            })
            .collect(),
    }
}

fn prompt(request: &local::RequestWire) -> Option<wire::Prompt> {
    if request.state != local::RequestState::Waiting || request.choice.is_some() || request.note.is_some() {
        return None;
    }
    let id = request.id.clone();
    if let Some(secret) = &request.secret {
        return Some(wire::Prompt::Secret {
            id,
            reason: secret.reason.clone(),
            fields: secret
                .fields
                .iter()
                .map(|f| wire::SecretField {
                    name: f.name.clone(),
                    label: f.label.clone(),
                    optional: f.optional,
                })
                .collect(),
        });
    }
    if request.kind == "question" && !request.questions.is_empty() {
        return Some(wire::Prompt::Questions {
            id,
            questions: request.questions.iter().map(question).collect(),
        });
    }
    (!request.answers.is_empty()).then(|| wire::Prompt::Permission {
        id,
        title: request.title.clone(),
        detail: request.detail.clone().or_else(|| request.path.clone()),
        answers: request
            .answers
            .iter()
            .map(|a| wire::Choice {
                id: a.answer.clone(),
                label: a.label(),
            })
            .collect(),
    })
}

pub(crate) fn thread(
    summary: &local::ThreadSummary,
    status: &local::RemoteStatus,
    opened: Option<&Opened>,
) -> wire::Thread {
    let mut desktop_waiting = Vec::new();
    if status.roots.contains(&summary.thread) {
        desktop_waiting.push(wire::DesktopWait::RootAsk);
    }
    if status.shares.contains(&summary.thread) || status.desktop.contains(&summary.thread) {
        desktop_waiting.push(wire::DesktopWait::WindowShare);
    }
    let pending = status
        .prompts
        .get(&summary.thread)
        .into_iter()
        .flatten()
        .filter_map(prompt)
        .collect();
    wire::Thread {
        updated: wire::SortKey(summary.updated),
        order: summary.order.map(wire::SortKey),
        id: summary.thread.clone(),
        title: summary.title.clone(),
        project: summary.project.clone(),
        instance: summary.instance.clone(),
        model: summary.model.clone(),
        effort: summary.effort.clone(),
        mode: summary.mode.clone(),
        archived: summary.archived,
        unread: summary.unread,
        working: summary.working,
        pending,
        desktop_waiting,
        details: Some(details::thread(summary, status, opened)),
        history: Some(history(summary)),
        delegation: summary.parent.as_deref().map(delegation::parent),
    }
}

#[cfg(test)]
mod tests;
