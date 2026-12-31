use super::*;
use crate::agent::{AgentEffect, types::AgentCommand};
use crowbar_protocol::lever::{
    ActivityAction, ActivityReport, ActivityThread, STOP_ACTIVITY_EFFECTS, StopTarget, activity_summary,
};
use std::sync::atomic::{AtomicU64, Ordering};

mod view;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Control {
    Open(String),
    Preview(String),
    Refresh,
    Close,
    Back,
    Stop(String),
}

pub(in crate::drawer::thread_list) struct Machine {
    pub(super) previous: Option<FocusHandle>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    selected: Control,
    threads: Vec<ActivityThread>,
    projects: Vec<crowbar_protocol::lever::ProjectResources>,
    review: Option<(String, Vec<StopTarget>)>,
    pending: Option<(u64, ActivityAction)>,
    notice: Option<String>,
    ticks: u8,
}

impl Machine {
    fn disconnect(&mut self) {
        self.threads.clear();
        self.projects.clear();
        self.review = None;
        self.pending = None;
        self.selected = Control::Close;
        self.notice = Some("Activity is offline. It will refresh when Lever reconnects.".into());
    }

    fn thread(&self) -> Option<&str> {
        match &self.selected {
            Control::Open(id) | Control::Preview(id) => Some(id),
            _ => None,
        }
    }

    fn controls(&self) -> Vec<Control> {
        if let Some((preview, _)) = &self.review {
            return vec![Control::Back, Control::Stop(preview.clone())];
        }
        let mut controls = Vec::new();
        for row in &self.threads {
            controls.push(Control::Open(row.thread.clone()));
            if row.can_stop() {
                controls.push(Control::Preview(row.thread.clone()));
            }
        }
        controls.extend([Control::Refresh, Control::Close]);
        controls
    }

    fn selected_row(&self) -> Option<usize> {
        self.thread()?;
        self.controls().iter().position(|c| c == &self.selected)
    }

    fn reveal(&self) {
        if let Some(index) = self.selected_row() {
            self.scroll.scroll_to_item(index);
        }
    }

    fn step(&mut self, key: &str) {
        if self.review.is_some() || self.threads.is_empty() || matches!(key, "pageup" | "pagedown") {
            crate::drawer::focus::scroll_by_key(&self.scroll, key, px(24.));
            return;
        }
        let last = self.threads.len() - 1;
        let current = self
            .thread()
            .and_then(|id| self.threads.iter().position(|r| r.thread == id));
        let index = match key {
            "home" => 0,
            "end" => last,
            "up" => current.map_or(last, |i| i.saturating_sub(1)),
            "down" => current.map_or(0, |i| (i + 1).min(last)),
            _ => return,
        };
        self.selected = Control::Open(self.threads[index].thread.clone());
        self.reveal();
    }

    fn snapshot(&mut self, threads: Vec<ActivityThread>) {
        let first = self.threads.is_empty() && !threads.is_empty();
        let previous = self.selected_row();
        self.threads = threads;
        if first {
            self.selected = self
                .threads
                .first()
                .map_or(Control::Refresh, |row| Control::Open(row.thread.clone()));
        } else if !self.controls().contains(&self.selected) {
            self.selected = Control::Refresh;
        }
        if previous != self.selected_row() {
            self.reveal();
        }
    }
}

impl AgentSurface {
    pub(super) fn begin_machine_activity(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.navigation().search_open() {
            self.dismiss_search(w, cx);
        }
        if self.model.read(cx).agent.state().list_view() {
            self.remember_list(Some(w), cx);
        } else {
            self.remember_place(Some(w), cx);
        }
        self.put_away_header_menus(w, cx);
        self.dispatch_intent(AgentIntent::ThreadCovered(true), w, cx);
        let previous = if self.stop_focus().focused(w).is_some() {
            None
        } else {
            self.navigation().chooser_origin(w, cx)
        };
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        self.navigation_mut().machine = Some(Machine {
            previous,
            focus,
            scroll: ScrollHandle::new(),
            selected: Control::Close,
            threads: Vec::new(),
            projects: Vec::new(),
            review: None,
            pending: None,
            notice: None,
            ticks: 0,
        });
        self.refresh_machine_activity(cx);
    }

    fn ask_activity(&mut self, query: ActivityAction, cx: &mut Context<Self>) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let connected = self.model.read(cx).agent.state().connected();
        let Some(machine) = &mut self.navigation_mut().machine else {
            return;
        };
        if !connected {
            machine.disconnect();
            cx.notify();
            return;
        }
        if machine
            .pending
            .as_ref()
            .is_some_and(|(_, action)| !matches!(action, ActivityAction::Read))
        {
            return;
        }
        let request = NEXT.fetch_add(1, Ordering::Relaxed);
        machine.pending = Some((request, query.clone()));
        machine.ticks = 0;
        machine.notice = None;
        self.apply_effects(
            vec![AgentEffect::SendLeverCommand(AgentCommand::InspectActivity {
                request,
                query,
            })],
            None,
            cx,
        );
        cx.notify();
    }

    pub(in crate::drawer) fn refresh_machine_activity(&mut self, cx: &mut Context<Self>) {
        if self
            .navigation()
            .machine
            .as_ref()
            .is_some_and(|machine| machine.review.is_none() && machine.pending.is_none())
        {
            self.ask_activity(ActivityAction::Read, cx);
        }
    }

    pub(in crate::drawer) fn disconnect_machine_activity(&mut self, cx: &mut Context<Self>) {
        if let Some(machine) = &mut self.navigation_mut().machine {
            machine.disconnect();
            cx.notify();
        }
    }

    pub(in crate::drawer) fn tick_machine_activity(&mut self, cx: &mut Context<Self>) {
        if self.navigation().machine.is_none() || !self.model.read(cx).agent.state().connected() {
            return;
        }
        let Some(machine) = &mut self.navigation_mut().machine else {
            return;
        };
        machine.ticks = machine.ticks.saturating_add(1);
        if machine.pending.is_some() && machine.ticks >= 15 {
            machine.pending = None;
            machine.notice = Some("No response from Lever. Refresh Activity to check the work.".into());
            cx.notify();
        } else if machine.ticks >= 5 && machine.notice.is_none() {
            self.refresh_machine_activity(cx);
        }
    }

    pub(in crate::drawer) fn receive_machine_activity(
        &mut self,
        request: u64,
        report: ActivityReport,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = &mut self.navigation_mut().machine else {
            return;
        };
        if machine.pending.as_ref().map(|(id, _)| *id) != Some(request) {
            return;
        }
        let Some((_, query)) = machine.pending.take() else {
            return;
        };
        machine.ticks = 0;
        match (query, report) {
            (ActivityAction::Read, ActivityReport::Machine { threads, projects }) => {
                machine.projects = projects;
                machine.snapshot(threads);
            }
            (ActivityAction::Preview { thread }, ActivityReport::Preview { preview, targets })
                if targets.first().is_some_and(|target| target.thread == thread) =>
            {
                machine.review = Some((preview, targets));
                machine.selected = Control::Back;
                w.focus(&machine.focus, cx);
                machine.scroll = ScrollHandle::new();
            }
            (ActivityAction::Stop { thread, .. }, ActivityReport::Stopped { thread: stopped }) if thread == stopped => {
                self.refresh_machine_activity(cx);
            }
            (_, ActivityReport::Unavailable { reason }) => machine.notice = Some(reason),
            _ => machine.notice = Some("Refresh Activity to check the work.".into()),
        }
        cx.notify();
    }

    pub(super) fn close_machine(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut machine) = self.navigation_mut().machine.take() else {
            return false;
        };
        if let Some((_, targets)) = machine.review.take() {
            if let Some(first) = targets.first() {
                machine.selected = Control::Preview(first.thread.clone());
            }
            machine.scroll = ScrollHandle::new();
            machine.reveal();
            self.navigation_mut().machine = Some(machine);
            self.refresh_machine_activity(cx);
        } else {
            self.dispatch_intent(AgentIntent::ThreadCovered(false), w, cx);
            w.focus(machine.previous.as_ref().unwrap_or(&self.focus), cx);
        }
        cx.notify();
        true
    }

    pub(in crate::drawer) fn tab_machine(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(machine) = &mut self.navigation_mut().machine else {
            return false;
        };
        let choices = machine.controls();
        let pos = choices.iter().position(|c| c == &machine.selected).unwrap_or_default();
        let step = if forward { 1 } else { choices.len() - 1 };
        machine.selected = choices[(pos + step) % choices.len()].clone();
        machine.reveal();
        cx.notify();
        true
    }

    pub(super) fn machine_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(machine) = &mut self.navigation_mut().machine else {
            return false;
        };
        if key == "escape" {
            return self.close_machine(w, cx);
        }
        machine.step(key);
        cx.notify();
        true
    }

    fn machine_control(&mut self, control: &Control, w: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = &mut self.navigation_mut().machine else {
            return;
        };
        if !machine.controls().contains(control) {
            return;
        }
        w.focus(&machine.focus, cx);
        machine.selected = control.clone();
        match control {
            Control::Close | Control::Back => {
                self.close_machine(w, cx);
            }
            Control::Refresh => self.refresh_machine_activity(cx),
            Control::Preview(thread) => self.ask_activity(ActivityAction::Preview { thread: thread.clone() }, cx),
            Control::Stop(preview) => {
                let Some((_, targets)) = machine.review.take() else {
                    return;
                };
                let Some(first) = targets.first() else { return };
                let thread = first.thread.clone();
                machine.selected = Control::Open(thread.clone());
                machine.scroll = ScrollHandle::new();
                machine.reveal();
                self.ask_activity(
                    ActivityAction::Stop {
                        thread,
                        preview: preview.clone(),
                    },
                    cx,
                );
            }
            Control::Open(id) => {
                let state = self.model.read(cx).agent.state();
                if !state.connected() || !state.may_leave() {
                    return;
                }
                let action = if state.list_view() {
                    ThreadAction::Open(id.clone())
                } else if state.thread() == Some(id) {
                    self.close_machine(w, cx);
                    self.return_to_thread(w, cx);
                    return;
                } else {
                    ThreadAction::VisitActivity(id.clone())
                };
                self.close_machine(w, cx);
                self.action(action, w, cx);
            }
        }
    }
}
