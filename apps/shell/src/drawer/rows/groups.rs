// SPDX-License-Identifier: MIT

use super::{Attachments, display_title, project_name, row_title_or_untitled};
use crate::agent::{
    AgentController, AgentRenderSnapshot, UnsentThreadDraft, display_folder_path,
    types::{FinishedTurn, format_local_second},
};
use crate::drawer::style::thread_matches;
use crowbar_actions::time_format::TimeFormat;
use crowbar_protocol::lever::{Decision, DecisionLink, ProjectSummary, RequestLink, ThreadState, ThreadSummary};
use std::collections::{HashMap, HashSet};

pub(crate) const PAGE_SIZE: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ActivityTarget {
    Request(RequestLink),
    Decision(DecisionLink),
    Holder(String),
    Thread(String, u64),
    Finished(String, FinishedTurn),
}

impl ActivityTarget {
    fn finished(row: &ThreadSummary) -> Option<Self> {
        FinishedTurn::of(row).map(|result| Self::Finished(row.thread.clone(), result))
    }

    pub(crate) fn outcome(&self) -> Option<&ThreadState> {
        match self {
            Self::Finished(_, result) => Some(&result.state),
            _ => None,
        }
    }

    pub(crate) fn decision<'a>(&self, thread: &'a ThreadSummary) -> Option<&'a Decision> {
        thread.decisions.iter().find(|d| match self {
            Self::Request(link) => d.link.matches_request(link),
            Self::Decision(link) => d.link == *link,
            _ => false,
        })
    }

    pub(crate) fn thread(&self) -> &str {
        match self {
            Self::Request(link) => &link.thread,
            Self::Decision(link) => &link.thread,
            Self::Holder(id) | Self::Thread(id, _) | Self::Finished(id, _) => id,
        }
    }
}

#[derive(Default)]
pub(crate) struct Activity {
    pub(crate) waiting: Vec<ActivityTarget>,
    pub(crate) held: Vec<ActivityTarget>,
    pub(crate) working: Vec<ActivityTarget>,
    pub(crate) stopping: Vec<ActivityTarget>,
    pub(crate) queued: Vec<ActivityTarget>,
    pub(crate) failed: Vec<ActivityTarget>,
    pub(crate) unread: Vec<ActivityTarget>,
    pub(crate) finished: Vec<ActivityTarget>,
    drafts: usize,
}

impl Activity {
    fn include(&mut self, thread: &ThreadSummary, shown: bool, stopping: &HashSet<String>) {
        let target = || ActivityTarget::Thread(thread.thread.clone(), thread.turns);
        if stopping.contains(&thread.thread) && (thread.working || thread.waiting) {
            self.stopping.push(target());
        } else if thread.waiting && thread.closing.is_none() {
            let mut tasks = false;
            for decision in &thread.decisions {
                let link = &decision.link;
                if link.thread == thread.thread && link.target.group().is_some() {
                    tasks = true;
                    if !thread.result_on_hold || !link.target.held() {
                        self.waiting.push(ActivityTarget::Decision(link.clone()));
                    }
                }
            }
            if !tasks && thread.pending.is_empty() {
                self.waiting.push(target());
            }
            self.waiting
                .extend(thread.pending.iter().map(|r| ActivityTarget::Request(r.link.clone())));
        } else if thread.working {
            self.working.push(target());
        } else if thread.state == ThreadState::Failed {
            self.failed
                .push(ActivityTarget::finished(thread).unwrap_or_else(target));
        } else if thread.unread && !shown {
            self.unread
                .push(ActivityTarget::finished(thread).unwrap_or_else(target));
        }
        if thread.queued {
            self.queued.push(target());
        }
        self.include_held(thread);
    }

    fn include_held(&mut self, thread: &ThreadSummary) {
        if thread.result_on_hold && thread.closing.is_none() {
            let before = self.held.len();
            self.held.extend(
                thread
                    .held_decisions()
                    .map(|d| ActivityTarget::Decision(d.link.clone())),
            );
            if before == self.held.len() {
                self.held.push(ActivityTarget::Holder(thread.thread.clone()));
            }
        }
    }

    pub(crate) fn for_mark(agent: &AgentController) -> Self {
        let stopping = agent.stopping_threads();
        let mut activity = Self::all(agent.marked_threads(), stopping);
        activity.waiting.extend(
            agent
                .state()
                .threads()
                .iter()
                .filter(|thread| !stopping.contains(&thread.thread))
                .flat_map(ThreadSummary::held_decisions)
                .map(|decision| ActivityTarget::Decision(decision.link.clone())),
        );
        activity
    }

    pub(crate) fn all<'a>(threads: impl IntoIterator<Item = &'a ThreadSummary>, stopping: &HashSet<String>) -> Self {
        let mut activity = Self::default();
        for thread in threads.into_iter().filter(|thread| !thread.archived) {
            activity.include(thread, false, stopping);
        }
        activity
    }

    pub(crate) fn live<'a>(threads: impl IntoIterator<Item = &'a ThreadSummary>, stopping: &HashSet<String>) -> Self {
        Self::all(
            threads.into_iter().filter(|t| t.working || t.waiting || t.queued),
            stopping,
        )
    }

    pub(crate) fn finished<'a>(threads: impl IntoIterator<Item = &'a ThreadSummary>) -> Self {
        Self {
            finished: threads.into_iter().filter_map(ActivityTarget::finished).collect(),
            ..Self::default()
        }
    }

    pub(crate) fn in_list(controller: &AgentRenderSnapshot, observed: &mut HashSet<String>) -> Self {
        let mut activity = Self::default();
        for thread in controller.state.threads() {
            let id = &thread.thread;
            if thread.archived {
                observed.remove(id);
            } else if thread.working || thread.waiting || thread.queued {
                if !observed.contains(id) {
                    observed.insert(id.clone());
                }
                activity.include(thread, false, &controller.stopping);
            } else {
                if !thread.unread || controller.looked_at.as_ref() == Some(id) {
                    observed.remove(id);
                }
                if observed.contains(id) {
                    activity.include(thread, false, &controller.stopping);
                } else if thread.result_on_hold {
                    activity.include_held(thread);
                }
            }
        }
        if activity.has_live_work() {
            activity.failed.clear();
            activity.unread.clear();
        }
        activity
    }

    pub(crate) fn has_live_work(&self) -> bool {
        !self.waiting.is_empty() || !self.working.is_empty() || !self.queued.is_empty() || !self.stopping.is_empty()
    }

    pub(crate) fn draft_count(&self) -> Option<String> {
        let unit = if self.drafts == 1 { "draft" } else { "drafts" };
        (self.drafts > 0).then(|| format!("{} {unit}", self.drafts))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TitleHint {
    pub(crate) number: usize,
    pub(crate) detail: String,
}

#[derive(Default)]
pub(crate) struct Group<'a> {
    pub(crate) id: Option<&'a str>,
    pub(crate) project: Option<&'a ProjectSummary>,
    pub(crate) drafts: Vec<&'a UnsentThreadDraft>,
    pub(crate) threads: Vec<&'a ThreadSummary>,
    pub(crate) activity: Activity,
    pub(crate) current: Option<(&'a str, String)>,
    pub(crate) selected: Option<&'a str>,
    pub(crate) more: Option<(&'a str, &'a str)>,
    attached: HashMap<&'a str, &'a str>,
    keep: HashSet<&'a str>,
    unfiltered_matches: Option<Vec<Vec<(i64, &'a str)>>>,
}

impl<'a> Group<'a> {
    pub(crate) fn name(&self, projects: &[ProjectSummary]) -> String {
        match self.project {
            Some(project) => project_name(project, projects),
            None if self.id.is_some() => "Project unavailable".into(),
            None if self.threads.iter().any(|t| t.project.is_some())
                || self.drafts.iter().any(|d| d.project.is_some()) =>
            {
                "Other threads".into()
            }
            None => "No project".into(),
        }
    }

    pub(crate) fn key(&self) -> &str {
        self.id.unwrap_or_default()
    }

    fn matching_titles(&self) -> Vec<Vec<(i64, &'a str)>> {
        if self.threads.len() + self.drafts.len() < 2 {
            return Vec::new();
        }
        let drafts: Vec<_> = self.drafts.iter().map(|d| (d.title(), d.id.as_str())).collect();
        let rows = self
            .threads
            .iter()
            .map(|t| (display_title(&t.title), t.started, t.thread.as_str()))
            .chain(drafts.iter().map(|(title, id)| (title.as_str(), 0, *id)));
        let mut first = HashMap::new();
        let mut matches = HashMap::new();
        for (title, at, id) in rows {
            let row = (at, id);
            if let Some(earlier) = first.insert(title, row) {
                matches.entry(title).or_insert_with(|| vec![earlier]).push(row);
            }
        }
        matches
            .into_values()
            .map(|mut group| {
                group.sort_unstable();
                group
            })
            .collect()
    }

    pub(crate) fn title_hints(&self, now: i64, format: TimeFormat) -> HashMap<&'a str, TitleHint> {
        let mut hints = HashMap::new();
        let local;
        let matches = if let Some(matches) = &self.unfiltered_matches {
            matches
        } else {
            local = self.matching_titles();
            &local
        };
        for group in matches {
            let mut starts = HashMap::new();
            for (index, &(at, id)) in group.iter().enumerate() {
                let time = if at > 0 {
                    format_local_second(at, now, format)
                } else {
                    None
                };
                let start = time.map(|time| format!("Started {time}"));
                starts.entry(start).or_insert_with(Vec::new).push((id, index + 1));
            }
            for (start, ids) in starts {
                let unique = start.filter(|_| ids.len() == 1);
                for (id, number) in ids {
                    let detail = unique.clone().unwrap_or_else(|| format!("ID {id}"));
                    hints.insert(id, TitleHint { number, detail });
                }
            }
        }
        hints
    }

    pub(crate) fn row_for<'b>(&'b self, target: &'b ActivityTarget) -> &'b str {
        self.attached
            .get(target.thread())
            .copied()
            .unwrap_or_else(|| target.thread())
    }

    pub(crate) fn page(&mut self, pages: Option<usize>, targets: &[(usize, String)], restoring: Option<&str>) {
        let mut hidden = None;
        let mut remaining = PAGE_SIZE;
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
                if remaining > 0 {
                    let (_, last) = hidden.get_or_insert((id, id));
                    *last = id;
                    remaining -= 1;
                }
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
        self.more = hidden;
    }
}

pub(crate) fn groups<'a>(controller: &'a AgentRenderSnapshot, query: &str) -> Vec<Group<'a>> {
    groups_for(controller, query, controller.focused_project.as_deref())
}

pub(crate) fn thread_hints(controller: &AgentController, format: TimeFormat) -> HashMap<&str, TitleHint> {
    let mut groups = HashMap::<_, Group<'_>>::new();
    let listed: HashSet<_> = controller.project().saved.iter().map(|p| p.id.as_str()).collect();
    for thread in controller.state().listed(false) {
        groups
            .entry(
                thread
                    .project
                    .as_deref()
                    .filter(|id| !controller.project().received_projects || listed.contains(id)),
            )
            .or_default()
            .threads
            .push(thread);
    }
    for draft in controller
        .visible_drafts()
        .filter(|draft| draft.side.is_none() && !controller.project().draft_in_archive(draft))
    {
        let project = draft
            .project
            .as_ref()
            .map(|p| p.id.as_str())
            .filter(|id| !controller.project().received_projects || listed.contains(id));
        groups.entry(project).or_default().drafts.push(draft);
    }
    let now = crate::agent::unix_now();
    groups
        .into_values()
        .flat_map(|group| group.title_hints(now, format))
        .collect()
}

fn groups_for<'a>(controller: &'a AgentRenderSnapshot, query: &str, focused: Option<&str>) -> Vec<Group<'a>> {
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
    let listed: HashSet<_> = controller.project.saved.iter().map(|p| p.id.as_str()).collect();
    let drafts = controller
        .unsent_threads
        .iter()
        .filter(|d| d.side.is_none() || !query.is_empty());
    let draft_project = |d: &'a UnsentThreadDraft| {
        d.side
            .as_deref()
            .and_then(|s| s.project.as_deref())
            .or_else(|| d.project.as_ref().map(|p| p.id.as_str()))
            .filter(|id| !controller.project.received_projects || listed.contains(id))
    };
    if !controller.project.received_projects {
        let ids = drafts.clone().filter_map(draft_project).chain(
            state
                .threads()
                .iter()
                .filter(|t| !t.archived)
                .filter_map(|t| t.project.as_deref()),
        );
        for id in ids {
            groups.entry(Some(id)).or_insert_with(|| {
                order.push(Some(id));
                Group {
                    id: Some(id),
                    ..Group::default()
                }
            });
        }
    }
    groups.insert(None, Group::default());
    order.push(None);
    for draft in drafts {
        if let Some(group) = groups.get_mut(&draft_project(draft)) {
            if controller.active_unsent.as_ref() == Some(&draft.id) {
                group.current = Some((&draft.id, draft.title()));
            }
            group.activity.drafts += 1;
            group.drafts.push(draft);
        }
    }
    let attachments = Attachments::of(state.threads());
    let project_of = |thread: &'a ThreadSummary| {
        attachments
            .originating(thread)
            .project
            .as_deref()
            .filter(|id| !controller.project.received_projects || listed.contains(id))
    };
    let beside = state.beside_parent().filter(|_| query.is_empty());
    for thread in state.threads().iter().filter(|t| !t.archived) {
        if let Some(group) = groups.get_mut(&project_of(thread)) {
            let id = thread.thread.as_str();
            let row = if query.is_empty() {
                attachments.originating(thread).thread.as_str()
            } else {
                id
            };
            if row != id {
                group.attached.insert(id, row);
            }
            if controller.selected_thread.as_deref() == Some(id) {
                group.current = Some((id, row_title_or_untitled(&thread.title)));
                group.selected = Some(row);
            }
            if thread.waiting
                || thread.result_on_hold
                || thread.working
                || thread.queued
                || group.selected == Some(row)
                || beside == Some(row)
                || controller.draft_threads.contains(id)
            {
                group.keep.insert(row);
            }
            group.activity.include(
                thread,
                controller.looked_at.as_deref() == Some(id),
                &controller.stopping,
            );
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
        .filter(|key| focused.is_none_or(|id| *key == Some(id)))
        .filter_map(|key| {
            let mut group = groups.remove(&key)?;
            let name_matches = query.is_empty()
                || thread_matches(
                    &group.name(&controller.project.saved),
                    group.project.map_or("", |p| &p.primary),
                    query,
                );
            if !name_matches {
                group.unfiltered_matches = Some(group.matching_titles());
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
