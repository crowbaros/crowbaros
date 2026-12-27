// SPDX-License-Identifier: MIT
use super::{ListPlace, ReadingPlace, ThreadAction};
use crowbar_protocol::lever::ProjectSummary;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Selection {
    Thread(String),
    Conversation { thread: String, project: String },
    Draft(String),
}

impl Selection {
    pub(crate) fn for_thread(thread: &str, project: Option<&str>) -> Self {
        match project {
            Some(project) => Self::Conversation {
                thread: thread.to_owned(),
                project: project.to_owned(),
            },
            None => Self::Thread(thread.to_owned()),
        }
    }

    pub(crate) fn thread(&self) -> Option<&str> {
        match self {
            Self::Thread(thread) | Self::Conversation { thread, .. } => Some(thread),
            Self::Draft(_) => None,
        }
    }

    pub(crate) fn conversation(&self) -> Option<&str> {
        match self {
            Self::Conversation { project, .. } => Some(project),
            _ => None,
        }
    }

    pub(crate) fn open(&self) -> ThreadAction {
        match self {
            Self::Thread(id) => ThreadAction::Open(id.clone()),
            Self::Conversation { thread, project } => ThreadAction::OpenConversation {
                thread: thread.clone(),
                project: project.clone(),
            },
            Self::Draft(id) => ThreadAction::OpenDraft(id.clone()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DrawerHistory {
    pub(crate) list: ListPlace,
    pub(crate) places: VecDeque<(String, ReadingPlace)>,
    pub(crate) focused: Option<String>,
    pub(crate) selected: Option<Selection>,
    pub(crate) last: HashMap<String, Selection>,
    manual: Option<Vec<String>>,
    recent: Vec<String>,
    visits: Vec<String>,
}

#[derive(Debug)]
pub(in crate::agent::controller) struct ProjectOrder {
    manual: Option<Vec<String>>,
    recent: Vec<String>,
    visible: Vec<(String, bool)>,
}

impl ProjectOrder {
    pub(in crate::agent::controller) fn applies(&self, projects: &[ProjectSummary]) -> bool {
        let current: HashSet<_> = projects.iter().map(|p| (&p.id, p.pinned)).collect();
        self.visible.len() == current.len() && self.visible.iter().all(|(id, pinned)| current.contains(&(id, *pinned)))
    }

    pub(in crate::agent::controller) fn changed(&self, history: &DrawerHistory, projects: &[ProjectSummary]) -> bool {
        history.manual != self.manual || self.visible.iter().map(|(id, _)| id).ne(projects.iter().map(|p| &p.id))
    }

    pub(in crate::agent::controller) fn restore(
        self,
        history: &mut DrawerHistory,
        projects: &mut Arc<[ProjectSummary]>,
    ) {
        let positions: HashMap<_, _> = self.visible.iter().enumerate().map(|(i, (id, _))| (id, i)).collect();
        Arc::make_mut(projects).sort_by_key(|p| positions.get(&p.id).copied());
        history.manual = self.manual;
        history.recent = self.recent;
    }
}

impl DrawerHistory {
    pub(in crate::agent::controller) fn current_order(&self, projects: &[ProjectSummary]) -> ProjectOrder {
        ProjectOrder {
            manual: self.manual.clone(),
            recent: self.recent.clone(),
            visible: projects.iter().map(|p| (p.id.clone(), p.pinned)).collect(),
        }
    }

    pub(crate) fn manual(&self) -> bool {
        self.manual.is_some()
    }

    pub(crate) fn visit(&mut self, id: &str) {
        if self
            .visits
            .first()
            .or(self.recent.first())
            .is_some_and(|first| first == id)
        {
            return;
        }
        self.visits.retain(|p| p != id);
        self.visits.insert(0, id.into());
    }

    pub(crate) fn settle(&mut self, projects: &mut Arc<[ProjectSummary]>) -> bool {
        if self.visits.is_empty() {
            return false;
        }
        self.take_visits();
        if self.manual.is_some() {
            return false;
        }
        let before: Vec<_> = projects.iter().map(|p| p.id.clone()).collect();
        self.order(Arc::make_mut(projects));
        projects.iter().map(|p| &p.id).ne(before.iter())
    }

    pub(crate) fn by_recent_use(&mut self, projects: &mut Arc<[ProjectSummary]>) {
        self.manual = None;
        self.take_visits();
        self.order(Arc::make_mut(projects));
    }

    fn take_visits(&mut self) {
        let visits = std::mem::take(&mut self.visits);
        self.recent.retain(|id| !visits.contains(id));
        self.recent.splice(0..0, visits);
    }

    pub(crate) fn move_project(&mut self, id: &str, up: bool, projects: &mut Arc<[ProjectSummary]>) {
        let Some(index) = projects.iter().position(|p| p.id == id) else {
            return;
        };
        let Some(other) = index.checked_add_signed(if up { -1 } else { 1 }) else {
            return;
        };
        if projects.get(other).is_some_and(|p| p.pinned == projects[index].pinned) {
            if self.manual.is_none() {
                let visited: HashSet<_> = self.recent.iter().collect();
                let unvisited: Vec<_> = projects
                    .iter()
                    .filter(|p| !visited.contains(&p.id))
                    .map(|p| p.id.clone())
                    .collect();
                self.recent.extend(unvisited);
            }
            let manual = self.manual.get_or_insert_with(Vec::new);
            let known: HashSet<_> = manual.iter().collect();
            let new: Vec<_> = projects
                .iter()
                .filter(|p| !known.contains(&p.id))
                .map(|p| p.id.clone())
                .collect();
            manual.extend(new);
            if let Some(first) = manual.iter().position(|item| item == id)
                && let Some(second) = manual.iter().position(|item| item == &projects[other].id)
            {
                manual.swap(first, second);
                Arc::make_mut(projects).swap(index, other);
            }
        }
    }

    fn order(&self, projects: &mut [ProjectSummary]) {
        let ids = self.manual.as_ref().unwrap_or(&self.recent);
        let order: HashMap<_, _> = ids.iter().enumerate().map(|(index, id)| (id, index)).collect();
        projects.sort_by_key(|p| (!p.pinned, order.get(&p.id).copied().unwrap_or(usize::MAX)));
    }

    pub(crate) fn refresh(&mut self, projects: &mut [ProjectSummary], hidden: &[ProjectSummary]) {
        let ids: HashSet<_> = projects.iter().chain(hidden).map(|p| &p.id).collect();
        self.recent.retain(|id| ids.contains(id));
        self.visits.retain(|id| ids.contains(id));
        if let Some(manual) = &mut self.manual {
            manual.retain(|id| ids.contains(id));
        }
        self.last.retain(|id, _| ids.contains(id));
        if self
            .focused
            .as_ref()
            .is_some_and(|id| !projects.iter().any(|p| p.id == *id))
        {
            self.focused = None;
        }
        self.order(projects);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn projects(ids: &[&str]) -> Arc<[ProjectSummary]> {
        ids.iter()
            .map(|id| serde_json::from_value(serde_json::json!({"id": id, "name": id, "primary": id})).unwrap())
            .collect()
    }

    fn ids(projects: &[ProjectSummary]) -> Vec<&str> {
        projects.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn manual_order_survives_reordering_while_a_project_is_hidden() {
        let mut history = DrawerHistory::default();
        let mut list = projects(&["one", "two", "three"]);
        history.move_project("two", true, &mut list);
        let mut visible = projects(&["two", "three"]);
        history.refresh(Arc::make_mut(&mut visible), &projects(&["one"]));
        history.move_project("three", true, &mut visible);
        history.refresh(Arc::make_mut(&mut list), &[]);
        assert_eq!(ids(&list), ["three", "one", "two"]);
    }

    #[test]
    fn settling_reports_a_change_only_when_the_order_moves() {
        let mut history = DrawerHistory::default();
        let mut list = projects(&["one", "two"]);
        history.visit("one");
        assert!(!history.settle(&mut list));
        history.visit("two");
        assert!(history.settle(&mut list));
        assert_eq!(ids(&list), ["two", "one"]);
        history.move_project("one", true, &mut list);
        assert_eq!(ids(&list), ["one", "two"]);
        history.visit("one");
        assert!(!history.settle(&mut list));
        assert_eq!(ids(&list), ["one", "two"]);
    }
}
