// SPDX-License-Identifier: MIT

use super::{ItemKind, LauncherItem, Model};
use crate::drawer;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::launcher) enum Status {
    Ask,
    Waiting,
    Working,
    Done,
}

impl Status {
    pub(in crate::launcher) fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask pending",
            Self::Waiting => "Waiting for you",
            Self::Working => "Working",
            Self::Done => "Done",
        }
    }
}

pub(super) fn threads(m: &Model, items: &mut Vec<LauncherItem>) {
    let state = m.agent.state();
    let rows = state.threads();
    let by_id: HashMap<_, _> = rows.iter().map(|row| (row.thread.as_str(), row)).collect();
    let mut activity = HashMap::new();
    for (threads, status) in [
        (state.working_threads(), Status::Working),
        (state.waiting_threads(), Status::Waiting),
        (state.ask_threads(), Status::Ask),
    ] {
        for id in threads {
            activity.insert(id.as_str(), status);
        }
    }
    let mut seen = HashSet::new();
    let ordered = state
        .ask_threads()
        .iter()
        .chain(state.waiting_threads())
        .chain(state.working_threads())
        .chain(rows.iter().map(|row| &row.thread));
    for id in ordered {
        if !seen.insert(id) {
            continue;
        }
        let row = by_id.get(id.as_str()).copied();
        if row.is_some_and(|r| r.archived) {
            continue;
        }
        let status = activity.get(id.as_str()).copied().unwrap_or_else(|| {
            if !state.watching() && row.is_some_and(|r| r.waiting) {
                Status::Waiting
            } else if !state.watching() && row.is_some_and(|r| r.working) {
                Status::Working
            } else {
                Status::Done
            }
        });
        let title = row
            .map(|r| r.title.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled thread");
        let project = row
            .and_then(|r| r.project.as_deref())
            .and_then(|p| m.agent.project().get(p));
        let mut details = vec![project.map_or_else(
            || "Agent".to_owned(),
            |p| drawer::rows::project_name(p, &m.agent.project().saved),
        )];
        if let Some(harness) = row.and_then(|r| r.harness_name.as_ref().or(r.instance.as_ref())) {
            details.push(harness.clone());
        }
        items.push(LauncherItem::new(
            format!("crowbaros:thread/{id}"),
            title.to_owned(),
            details.join(" · "),
            &format!(
                "thread {} {} {}",
                details.join(" "),
                status.label(),
                if status == Status::Ask { "request waiting" } else { "" }
            ),
            ItemKind::Thread { id: id.clone(), status },
        ));
    }
}

pub(super) fn scripts(m: &Model, items: &mut Vec<LauncherItem>) {
    if !m.agent.state().connected() {
        return;
    }
    for action in &m.scripts.saved {
        let Some(project) = m.agent.project().get(&action.project) else {
            continue;
        };
        if project.name != action.project_name
            || (project.primary != action.folder && !project.folders.contains(&action.folder))
        {
            continue;
        }
        let mut details = format!("{} · {}", action.project_name, action.folder);
        if let Some(status) = m.scripts.status(action) {
            details = format!("{status} · {details}");
        }
        items.push(LauncherItem::new(
            format!("crowbaros:project-action/{}/{}", action.project, action.script_id),
            action.name.clone(),
            details,
            &format!("project action run {}", action.project_name),
            ItemKind::ProjectAction(action.clone()),
        ));
    }
}

pub(super) fn ask(m: &Model) -> LauncherItem {
    let state = m.agent.state();
    let reason = if !state.connected() {
        Some("Lever is offline · Open a draft in the Agent’s surface".to_owned())
    } else if state.no_harness() {
        Some("No harness is on · Open the Agent’s surface for setup".to_owned())
    } else if state.new_thread_needs_setup() {
        Some("Finish Model setup in Lever Settings to send".to_owned())
    } else {
        state
            .new_thread_instance_unusable()
            .map(|reason| format!("{} · Open a draft in the Agent’s surface", reason.chip_label()))
    };
    let send = reason.is_none();
    LauncherItem::new(
        "crowbaros:ask".into(),
        "Ask Agent".into(),
        reason.unwrap_or_else(|| "Start a new thread in the Agent’s surface · Ctrl+Enter".into()),
        "",
        ItemKind::Ask { send },
    )
}
