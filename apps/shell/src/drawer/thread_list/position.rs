// SPDX-License-Identifier: MIT
use super::*;
use std::{cell::RefCell, rc::Rc};

pub(super) enum SidebarFocus {
    Row(String),
    Activity(requests::Kind),
}

pub(super) struct DraftSelection {
    key: String,
    text: u64,
    selection: (usize, usize),
    sidebar: Option<SidebarFocus>,
}

fn return_target(id: &str) -> &str {
    id.strip_prefix("stop-")
        .filter(|row| row.starts_with("thread:"))
        .unwrap_or(id)
}

impl Navigation {
    pub(super) fn chooser_origin(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        let focus = window.focused(cx)?;
        if self.stop_all_focus.as_ref() == Some(&focus) {
            return None;
        }
        let Some(row) = self.rows.iter().find(|row| row.focus == focus) else {
            return Some(focus);
        };
        let target = return_target(&row.id);
        self.rows
            .iter()
            .find(|row| row.id == target)
            .map(|row| row.focus.clone())
    }

    pub(in crate::drawer) fn remember_draft(
        &mut self,
        intent: &AgentIntent,
        agent: &agent::AgentController,
        input: &crate::composer::Composer,
        window: &Window,
        filter: &FocusHandle,
    ) -> bool {
        let leaving = match intent {
            AgentIntent::Action(ThreadAction::List) => true,
            AgentIntent::VisitHistory { .. }
            | AgentIntent::Action(
                ThreadAction::OpenRequest(_)
                | ThreadAction::OpenDecision(_)
                | ThreadAction::VisitActivity(_)
                | ThreadAction::Goal(agent::controller::GoalAction::Follow(_)),
            ) => !agent.visiting_activity(),
            _ => false,
        };
        if !leaving || agent.state().list_view() || agent.pending_question().is_some() {
            return false;
        }
        let sidebar = if !self.list_shown || self.in_thread_area {
            None
        } else if self.keeps_focus(filter, window) {
            Some(SidebarFocus::Row("filter".to_owned()))
        } else if let Some(row) = self.rows.iter().find(|row| self.keeps_focus(&row.focus, window)) {
            Some(SidebarFocus::Row(return_target(&row.id).to_owned()))
        } else {
            requests::Kind::ALL
                .into_iter()
                .zip(&self.activity_focus)
                .find_map(|(kind, focus)| {
                    self.keeps_focus(focus.as_ref()?, window)
                        .then_some(SidebarFocus::Activity(kind))
                })
        };
        self.before_visit = Some(DraftSelection {
            key: agent.current_draft_key(),
            text: gpui::hash(&input.text()),
            selection: input.selection(),
            sidebar,
        });
        true
    }

    pub(super) fn returning_row(&mut self) -> Option<String> {
        match self
            .sidebar_return
            .take_if(|focus| matches!(focus, SidebarFocus::Row(_)))
        {
            Some(SidebarFocus::Row(id)) => Some(id),
            _ => None,
        }
    }

    pub(in crate::drawer) fn forget_visit(&mut self) {
        self.before_visit = None;
        self.sidebar_return = None;
    }

    pub(in crate::drawer) fn returning_selection(
        &mut self,
        agent: &agent::AgentController,
        input: &crate::composer::Composer,
    ) -> Option<(usize, usize)> {
        if agent.visiting_activity() || agent.state().list_view() {
            return None;
        }
        let saved = self.before_visit.take()?;
        if agent.pending_question().is_some() || saved.key != agent.current_draft_key() {
            return None;
        }
        self.sidebar_return = saved.sidebar;
        (saved.text == gpui::hash(&input.text())).then_some(saved.selection)
    }

    pub(in crate::drawer) fn from_place(place: agent::controller::ListPlace) -> Self {
        Self {
            expanded: place.expanded,
            details: place.details,
            pages: place.pages,
            restore_offset: Some(place.offset),
            restore_focus: place.focus.as_deref().map(return_target).map(str::to_owned),
            ..Self::default()
        }
    }

    pub(in crate::drawer) fn restore_position(&mut self, place: &agent::controller::ListPlace) {
        self.restore_focus = place.focus.as_deref().map(return_target).map(str::to_owned);
        self.page_end = None;
        self.restore_offset = Some(place.offset);
    }

    pub(in crate::drawer) fn place(
        &self,
        window: Option<&Window>,
        filter: &Entity<crowbar_ui::TextInput>,
        cx: &App,
    ) -> agent::controller::ListPlace {
        let focus = if let Some(w) = window {
            if filter.focus_handle(cx).is_focused(w) {
                Some("filter".to_owned())
            } else {
                self.focused(w).map(|i| self.rows[i].id.clone())
            }
        } else {
            self.last_focus.clone()
        };
        agent::controller::ListPlace {
            expanded: self.expanded.clone(),
            details: self.details.clone(),
            pages: self.pages.clone(),
            filter: filter.read(cx).text().to_owned(),
            offset: f32::from(self.sidebar.offset().y).round() as i32,
            focus,
        }
    }

    pub(super) fn expanded(&self, id: &str) -> bool {
        if self.query.is_empty() {
            self.expanded.contains(id) != id.is_empty()
        } else {
            !self.search_folded.contains(id)
        }
    }

    pub(in crate::drawer) fn restore_project_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) -> bool {
        let Some(source) = self.settings_return.take() else {
            return false;
        };
        let Some(row) = self.rows.iter().find(|row| row.id == source) else {
            return false;
        };
        window.focus(&row.focus, cx);
        true
    }

    pub(in crate::drawer) fn focused(&self, window: &Window) -> Option<usize> {
        self.rows.iter().position(|row| row.focus.is_focused(window))
    }

    pub(in crate::drawer) fn sidebar_focus(&mut self, cx: &App) -> &FocusHandle {
        self.sidebar_focus.get_or_insert_with(|| cx.focus_handle())
    }

    pub(in crate::drawer) fn sidebar_focused(&self, window: &Window, cx: &App) -> bool {
        self.sidebar_focus
            .as_ref()
            .is_some_and(|panel| panel.contains_focused(window, cx))
    }

    pub(in crate::drawer) fn change_scope(&mut self, id: Option<&str>) {
        self.restore_offset = Some(0);
        self.restore_focus = None;
        self.page_end = None;
        self.focus_first = true;
        self.dirty = true;
        if let Some(id) = id {
            self.expanded.insert(id.to_owned());
        }
    }

    pub(super) fn focus_row(
        &self,
        frame: &Rc<RefCell<crate::drawer::ControlFrame>>,
        row: &ListControl,
        w: &mut Window,
        cx: &mut App,
    ) {
        w.focus(&row.focus, cx);
        self.reveal_through(frame, row, None, w, cx);
    }

    pub(super) fn reveal_through(
        &self,
        frame: &Rc<RefCell<crate::drawer::ControlFrame>>,
        row: &ListControl,
        page_end: Option<String>,
        w: &mut Window,
        cx: &mut App,
    ) {
        let scroll = self.sidebar.clone();
        let frame = frame.clone();
        let id = row.id.clone();
        let focus = row.focus.clone();
        let first = self.rows.first().is_some_and(|item| item.id == id);
        w.defer(cx, move |window, _| {
            let frame = frame.borrow();
            let Some((_, bounds, _)) = frame.controls.iter().find(|(key, _, _)| *key == id) else {
                return;
            };
            let area = scroll.bounds();
            let below = px(style::LIST_EDGE);
            let above = if first { px(16.) } else { below };
            let bottom = page_end
                .and_then(|last| frame.controls.iter().find(|(key, _, _)| *key == last))
                .map_or(bounds.bottom(), |(_, last, _)| bounds.bottom().max(last.bottom()));
            let delta = if bounds.top() < area.top() + above || bottom - bounds.top() + above + below > area.size.height
            {
                area.top() + above - bounds.top()
            } else {
                (area.bottom() - below - bottom).min(px(0.))
            };
            if delta != px(0.) && focus.is_focused(window) {
                let mut offset = scroll.offset();
                offset.y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                window.refresh();
            }
        });
    }

    pub(super) fn targets(&self, window: &Window) -> HashMap<String, Vec<(usize, String)>> {
        let mut targets: HashMap<_, Vec<_>> = HashMap::new();
        let mut index = 0;
        let mut owner = None;
        for row in &self.rows {
            if row.heading {
                index = 0;
                owner = None;
            } else if let Some(id) = row.id.strip_prefix("thread:") {
                owner = Some((index, id));
                index += 1;
            }
            if (self.keeps_focus(&row.focus, window) || self.pointer.as_ref() == Some(&row.id))
                && let Some((index, id)) = owner.take()
            {
                let project = row.project.clone().unwrap_or_default();
                targets.entry(project).or_default().push((index, id.to_owned()));
            }
        }
        targets
    }
}
