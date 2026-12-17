// SPDX-License-Identifier: MIT

use super::{Stand, project_name, row_title_or_untitled};
use crate::agent::{AgentRenderSnapshot, UnsentThreadDraft, display_folder_path};
use crate::drawer::style::thread_matches;
use crowbar_protocol::lever::{ProjectSummary, RequestLink, ThreadState, ThreadSummary};
use std::collections::{HashMap, HashSet};

pub(crate) const PAGE_SIZE: usize = 5;

#[derive(Default)]
pub(crate) struct Activity {
    pub(crate) waiting: usize,
    pub(crate) working: usize,
    pub(crate) links: Vec<RequestLink>,
    failed: usize,
    unread: usize,
    drafts: usize,
    queued: usize,
}

impl Activity {
    fn include(&mut self, thread: &ThreadSummary, shown: bool) {
        if thread.waiting {
            self.waiting += thread.pending.len().max(1);
            self.links
                .extend(thread.pending.iter().map(|request| request.link.clone()));
        } else if thread.working {
            self.working += 1;
        } else if thread.state == ThreadState::Failed {
            self.failed += 1;
        } else if thread.unread && !shown {
            self.unread += 1;
        }
        if thread.queued {
            self.queued += 1;
        }
    }

    pub(crate) fn all(threads: &[ThreadSummary]) -> Self {
        let mut activity = Self::default();
        for thread in threads.iter().filter(|thread| !thread.archived) {
            activity.include(thread, false);
        }
        activity
    }

    pub(crate) fn urgent(&self) -> Option<(Stand, String)> {
        [
            (self.waiting, Stand::Waiting, "waiting"),
            (self.failed, Stand::Failed, "failed"),
            (self.working, Stand::Working, "working"),
            (self.queued, Stand::Queued, "queued"),
            (self.unread, Stand::Done, "unread"),
            (
                self.drafts,
                Stand::Draft,
                if self.drafts == 1 { "draft" } else { "drafts" },
            ),
        ]
        .into_iter()
        .find(|(count, _, _)| *count > 0)
        .map(|(count, stand, label)| (stand, format!("{count} {label}")))
    }
}

#[derive(Default)]
pub(crate) struct Group<'a> {
    pub(crate) id: Option<&'a str>,
    pub(crate) project: Option<&'a ProjectSummary>,
    pub(crate) drafts: Vec<&'a UnsentThreadDraft>,
    pub(crate) threads: Vec<&'a ThreadSummary>,
    pub(crate) activity: Activity,
    pub(crate) current: Option<String>,
    pub(crate) selected: Option<&'a str>,
    keep: HashSet<&'a str>,
}

impl<'a> Group<'a> {
    pub(crate) fn name(&self, projects: &[ProjectSummary]) -> String {
        match self.project {
            Some(project) => project_name(project, projects),
            None if self.id.is_some() => "Project unavailable".into(),
            None => "No project".into(),
        }
    }

    pub(crate) fn key(&self) -> &str {
        self.id.unwrap_or_default()
    }

    pub(crate) fn page(
        &mut self,
        pages: Option<usize>,
        targets: &[(usize, String)],
        restoring: Option<&str>,
    ) -> Option<&'a str> {
        let mut hidden = None;
        let mut extra = pages.map_or(usize::MAX, |count| count.saturating_mul(PAGE_SIZE));
        let mut recent = 0;
        self.threads.retain(|thread| {
            recent += 1;
            let id = thread.thread.as_str();
            if recent <= PAGE_SIZE || self.keep.contains(id) {
                true
            } else if extra > 0 {
                extra -= 1;
                true
            } else if restoring == Some(id) || targets.iter().any(|(_, key)| key == id) {
                true
            } else {
                hidden.get_or_insert(id);
                false
            }
        });
        let held: Vec<_> = targets
            .iter()
            .filter_map(|(index, id)| {
                let i = self.threads.iter().position(|t| &t.thread == id)?;
                Some((*index, self.threads.remove(i)))
            })
            .collect();
        for (index, thread) in held {
            self.threads.insert(index.min(self.threads.len()), thread);
        }
        hidden
    }
}

pub(crate) fn groups<'a>(controller: &'a AgentRenderSnapshot, query: &str) -> Vec<Group<'a>> {
    let state = &controller.state;
    let mut groups: HashMap<_, Group<'a>> = HashMap::new();
    let mut order = Vec::new();
    for project in controller.project.saved.iter() {
        let id = Some(project.id.as_str());
        order.push(id);
        groups.insert(
            id,
            Group {
                id,
                project: Some(project),
                ..Group::default()
            },
        );
    }
    let mut group = |key: Option<&'a str>| {
        if !groups.contains_key(&key) && key.is_some() {
            order.push(key);
        }
        groups.entry(key).or_insert_with(|| Group {
            id: key,
            ..Group::default()
        });
    };
    let drafts = controller
        .unsent_threads
        .iter()
        .filter(|d| d.side.is_none() || !query.is_empty());
    let draft_project = |d: &'a UnsentThreadDraft| {
        d.side
            .as_deref()
            .and_then(|s| s.project.as_deref())
            .or_else(|| d.project.as_ref().map(|p| p.id.as_str()))
    };
    for draft in drafts.clone() {
        group(draft_project(draft));
    }
    for thread in state.threads().iter().filter(|t| !t.archived) {
        group(thread.project.as_deref());
    }
    order.push(None);
    for draft in drafts {
        if let Some(group) = groups.get_mut(&draft_project(draft)) {
            if controller.active_unsent.as_ref() == Some(&draft.id) {
                group.current = Some(draft.title());
            }
            group.activity.drafts += 1;
            group.drafts.push(draft);
        }
    }
    let attached_to = |thread: &'a ThreadSummary| {
        let task = thread
            .parent
            .as_ref()
            .filter(|p| !p.independent)
            .map(|p| p.thread.as_str());
        task.or_else(|| {
            thread
                .side
                .as_ref()
                .filter(|s| !s.independent)
                .map(|s| s.thread.as_str())
        })
    };
    let owners: HashMap<_, _> = state
        .threads()
        .iter()
        .filter(|t| !t.archived && attached_to(t).is_none())
        .map(|t| (t.thread.as_str(), t.project.as_deref()))
        .collect();
    let project_of = |thread: &'a ThreadSummary| {
        attached_to(thread)
            .and_then(|parent| owners.get(parent).copied())
            .unwrap_or(thread.project.as_deref())
    };
    let beside = state.beside_parent().filter(|_| query.is_empty());
    for thread in state.threads().iter().filter(|t| !t.archived) {
        if let Some(group) = groups.get_mut(&project_of(thread)) {
            let id = thread.thread.as_str();
            let row = attached_to(thread)
                .filter(|parent| query.is_empty() && owners.contains_key(parent))
                .unwrap_or(id);
            if controller.selected_thread.as_deref() == Some(id) {
                group.current = Some(row_title_or_untitled(&thread.title));
                group.selected = Some(row);
            }
            if thread.waiting
                || group.selected == Some(row)
                || beside == Some(row)
                || controller.draft_threads.contains(id)
            {
                group.keep.insert(row);
            }
            group
                .activity
                .include(thread, controller.looked_at.as_deref() == Some(thread.thread.as_str()));
            group.activity.drafts += usize::from(controller.draft_threads.contains(&thread.thread));
        }
    }
    for thread in state.listed(!query.is_empty()) {
        if let Some(group) = groups.get_mut(&project_of(thread)) {
            group.threads.push(thread);
        }
    }
    let home = controller.project.browse_home.as_deref();
    order
        .into_iter()
        .filter(|key| controller.focused_project.as_deref().is_none_or(|id| *key == Some(id)))
        .filter_map(|key| {
            let mut group = groups.remove(&key)?;
            let name_matches = query.is_empty()
                || thread_matches(
                    &group.name(&controller.project.saved),
                    group.project.map_or("", |p| &p.primary),
                    query,
                );
            if !name_matches {
                group
                    .drafts
                    .retain(|d| thread_matches(&d.title(), d.folder().unwrap_or_default(), query));
                group
                    .threads
                    .retain(|t| thread_matches(&t.title, &display_folder_path(&t.cwd, home), query));
            }
            (group.project.is_some() && name_matches || !group.drafts.is_empty() || !group.threads.is_empty())
                .then_some(group)
        })
        .collect()
}
