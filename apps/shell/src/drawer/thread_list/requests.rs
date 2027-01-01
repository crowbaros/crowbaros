// SPDX-License-Identifier: MIT

pub(super) mod machine;

use super::super::focus::activate_with_source;
use super::*;
use crate::agent::controller::DraftPlace;
use crowbar_protocol::lever::{Decision, DecisionLink, DecisionTarget, RequestLink, ThreadState};
use rows::ActivityTarget;
use std::fmt::Write as _;
use std::rc::Rc;

pub(in crate::drawer) fn control_id(link: &RequestLink) -> String {
    let kind = if link.share { "share" } else { "request" };
    format!("waiting:{}:{}:{kind}:{}", link.thread, link.turn, link.request)
}

pub(in crate::drawer) fn decision_control(link: &DecisionLink) -> String {
    let (kind, id) = link.target.identity();
    let mut key = format!("waiting:{}:{}:{kind}:{id}", link.thread, link.turn);
    match &link.target {
        DecisionTarget::Start { group, need, .. } => {
            let _ = write!(key, ":{group}:{}", need.as_str());
        }
        DecisionTarget::Recovery { revision, .. } | DecisionTarget::Review { revision, .. } => {
            let _ = write!(key, ":{revision}");
        }
        _ => {}
    }
    key
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Waiting,
    Held,
    Working,
    Stopping,
    Queued,
    Failed,
    Unread,
    Finished,
}

pub(super) enum Scope<'a> {
    All,
    Project(&'a str, &'a str),
    Folder(&'a str, &'a rows::Activity),
}

impl Kind {
    const LIVE: [Self; 4] = [Self::Waiting, Self::Working, Self::Queued, Self::Stopping];
    pub(super) const ALL: [Self; 7] = [
        Self::Waiting,
        Self::Failed,
        Self::Working,
        Self::Queued,
        Self::Stopping,
        Self::Held,
        Self::Unread,
    ];

    pub(super) fn project(group: &rows::Group<'_>, expanded: bool) -> Option<Self> {
        let activity = &group.activity;
        if !expanded {
            return Self::ALL.into_iter().find(|kind| !kind.targets(activity).is_empty());
        }
        if !activity.waiting.is_empty() {
            return Some(Self::Waiting);
        }
        group.more?;
        if activity.failed.is_empty() && activity.unread.is_empty() {
            return None;
        }
        let listed: HashSet<_> = group.threads.iter().map(|thread| thread.thread.as_str()).collect();
        [Self::Failed, Self::Unread].into_iter().find(|kind| {
            kind.targets(activity)
                .iter()
                .any(|target| !listed.contains(group.row_for(target)))
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Held => "held",
            Self::Working => "working",
            Self::Stopping => "stopping",
            Self::Queued => "queued",
            Self::Failed => "failed",
            Self::Unread => "unread",
            Self::Finished => "finished",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting for you",
            Self::Held => "Threads with results on hold",
            Self::Working => "Working threads",
            Self::Stopping => "Stopping threads",
            Self::Queued => "Queued threads",
            Self::Failed => "Failed threads",
            Self::Unread => "Unread threads",
            Self::Finished => "Finished threads",
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::Waiting => "No requests waiting",
            Self::Held => "No results on hold",
            Self::Working => "No threads working",
            Self::Stopping => "No threads stopping",
            Self::Queued => "No threads queued",
            Self::Failed => "No failed threads",
            Self::Unread => "No unread threads",
            Self::Finished => "No finished threads",
        }
    }

    pub(super) fn targets(self, activity: &rows::Activity) -> &[ActivityTarget] {
        match self {
            Self::Waiting => &activity.waiting,
            Self::Held => &activity.held,
            Self::Working => &activity.working,
            Self::Stopping => &activity.stopping,
            Self::Queued => &activity.queued,
            Self::Failed => &activity.failed,
            Self::Unread => &activity.unread,
            Self::Finished => &activity.finished,
        }
    }

    fn count<'a>(self, targets: impl Iterator<Item = &'a ActivityTarget>) -> usize {
        if self == Self::Held {
            targets.map(ActivityTarget::thread).collect::<HashSet<_>>().len()
        } else {
            targets.count()
        }
    }

    fn current<'a>(
        self,
        agent: &agent::AgentController,
        targets: impl IntoIterator<Item = &'a ActivityTarget>,
    ) -> rows::Activity {
        if matches!(self, Self::Waiting | Self::Working) {
            return rows::Activity::for_mark(agent);
        }
        let ids: HashSet<_> = targets.into_iter().map(ActivityTarget::thread).collect();
        let threads = agent
            .state()
            .threads()
            .iter()
            .filter(|t| ids.contains(t.thread.as_str()));
        if self == Self::Finished {
            rows::Activity::finished(threads)
        } else {
            rows::Activity::all(threads, agent.stopping_threads())
        }
    }
}

struct Choice {
    target: ActivityTarget,
    title: String,
    source: String,
}

impl Choice {
    fn source_key(&self) -> (&str, Option<&str>) {
        let title = (!matches!(self.target, ActivityTarget::Request(_))).then_some(self.title.as_str());
        (&self.source, title)
    }
}

fn shared_sources<'a>(choices: &[Choice], harness: impl Fn(&Choice) -> Option<&'a str>) -> Vec<usize> {
    let mut owners = HashMap::new();
    let mut shared = HashSet::new();
    for choice in choices {
        let key = (choice.source_key(), harness(choice));
        if let Some(owner) = owners.insert(key, choice.target.thread())
            && owner != choice.target.thread()
        {
            shared.insert(key);
        }
    }
    choices
        .iter()
        .enumerate()
        .filter_map(|(i, c)| shared.contains(&(c.source_key(), harness(c))).then_some(i))
        .collect()
}

pub(super) struct Chooser {
    kind: Kind,
    choices: Vec<Choice>,
    index: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

impl Navigation {
    pub(in crate::drawer) fn show_list(&mut self, shown: bool) {
        self.list_shown = shown;
        if !shown {
            self.sidebar_return = None;
            self.clear_activity();
        }
    }

    fn clear_activity(&mut self) {
        self.observed_work.clear();
        self.activity_height.set(px(0.));
        self.activity_above = 0;
        self.activity_below = false;
    }

    fn activity_above_list(&mut self, count: usize, window: &Window) -> usize {
        let extra = count.saturating_sub(self.activity_above);
        let room = self.sidebar.bounds().bottom() - window.mouse_position().y;
        let keep_rows = self.pointer.is_some() && room >= px(34.) * extra as f32;
        self.activity_below = extra > 0 && (self.activity_below || keep_rows);
        if !self.activity_below {
            self.activity_above = count;
        }
        self.activity_above
    }

    pub(super) fn keeps_focus(&self, focus: &FocusHandle, window: &Window) -> bool {
        focus.is_focused(window)
            || self.machine.as_ref().and_then(|machine| machine.previous.as_ref()) == Some(focus)
            || self.chooser.as_ref().and_then(|chooser| chooser.previous.as_ref()) == Some(focus)
    }

    pub(in crate::drawer) fn choosing_request(&self) -> bool {
        self.chooser.is_some() || self.machine.is_some()
    }

    pub(in crate::drawer) fn leave_requests(&mut self) {
        self.chooser = None;
        self.machine = None;
    }
}

pub(in crate::drawer) fn visit(
    work: Option<(agent::Mark, rows::Activity)>,
) -> impl FnOnce(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>) {
    move |surface, w, cx| {
        if let Some((mark, activity)) = work {
            surface.visit_activity(mark, &activity, w, cx);
        }
    }
}

impl AgentSurface {
    pub(in crate::drawer) fn show_machine_activity(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.busy_for_activity(cx) {
            self.begin_machine_activity(w, cx);
        }
    }

    pub(in crate::drawer) fn busy_for_activity(&self, cx: &App) -> bool {
        let agent = &self.model.read(cx).agent;
        !agent.can_open_desktop_target()
            || agent.opening_request()
            || agent.project_form_open()
            || agent.confirm_delete()
            || agent.confirm_promotion()
            || agent.folder_picker_open()
            || agent.share_menu_open()
            || agent.header_menu_open()
            || self.navigation().choosing_request()
            || self.thread_menu_open()
            || self.picker_open
            || self.renaming.is_some()
            || self.has_quote_popover()
            || self.has_lightbox()
            || agent.file_picker_open()
    }

    fn visit_activity(&mut self, mark: agent::Mark, activity: &rows::Activity, w: &mut Window, cx: &mut Context<Self>) {
        let state = self.model.read(cx).agent.state();
        let kind = match mark {
            agent::Mark::Waiting if activity.waiting.is_empty() => Kind::Stopping,
            agent::Mark::Waiting => Kind::Waiting,
            agent::Mark::Working => Kind::Working,
            agent::Mark::Done => Kind::Finished,
            _ => return,
        };
        let targets = kind.targets(activity);
        if let [target] = targets
            && !matches!(target, ActivityTarget::Request(_) | ActivityTarget::Decision(_))
            && state.thread() == Some(target.thread())
            && !state.list_view()
        {
            return;
        }
        self.show_activity(kind, targets, w, cx);
    }

    pub(in crate::drawer) fn cancel_request_open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).agent.opening_request() {
            self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        }
    }

    pub(in crate::drawer) fn dismiss_requests(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.navigation().machine.is_some() {
            return self.close_machine(w, cx);
        }
        let Some(chooser) = self.navigation_mut().chooser.take() else {
            return false;
        };
        self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        self.dispatch_intent(AgentIntent::ThreadCovered(false), w, cx);
        w.focus(chooser.previous.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
        true
    }

    pub(in crate::drawer) fn show_requests(
        &mut self,
        links: &[ActivityTarget],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_activity(Kind::Waiting, links, w, cx);
    }

    fn open_activity(&mut self, kind: Kind, target: &ActivityTarget, w: &mut Window, cx: &mut Context<Self>) {
        let agent = &self.model.read(cx).agent;
        let state = agent.state();
        if !state.connected() || !state.may_leave() || !kind.targets(&kind.current(agent, [target])).contains(target) {
            return;
        }
        let action = match target {
            ActivityTarget::Request(link) => ThreadAction::OpenRequest(link.clone()),
            ActivityTarget::Decision(link) => ThreadAction::OpenDecision(link.clone()),
            ActivityTarget::Holder(id) | ActivityTarget::Thread(id, _) | ActivityTarget::Finished(id, _)
                if !state.list_view() =>
            {
                if state.thread() == Some(id) {
                    self.dismiss_requests(w, cx);
                    self.return_to_thread(w, cx);
                    return;
                }
                ThreadAction::VisitActivity(id.clone())
            }
            ActivityTarget::Holder(id) | ActivityTarget::Thread(id, _) | ActivityTarget::Finished(id, _) => {
                ThreadAction::Open(id.clone())
            }
        };
        self.action(action, w, cx);
    }

    fn show_activity(&mut self, kind: Kind, targets: &[ActivityTarget], w: &mut Window, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        if self.navigation().search_open() {
            self.dismiss_search(w, cx);
        }
        if self.model.read(cx).agent.state().list_view() {
            self.remember_list(Some(w), cx);
        }
        if let [target] = targets {
            self.open_activity(kind, target, w, cx);
            return;
        }
        let agent = &self.model.read(cx).agent;
        let state = agent.state();
        if !state.connected() || !state.may_leave() {
            return;
        }
        let current = kind.current(agent, targets);
        let active: HashSet<_> = kind.targets(&current).iter().collect();
        let threads: HashMap<_, _> = state.threads().iter().map(|row| (row.thread.as_str(), row)).collect();
        let attachments = rows::Attachments::of(state.threads());
        let mut choices = targets
            .iter()
            .filter(|target| active.contains(target))
            .filter_map(|target| {
                let thread = threads.get(target.thread())?;
                if let Some(decision) = target.decision(thread) {
                    return Some(Choice {
                        target: target.clone(),
                        title: rows::decision_title(decision),
                        source: rows::decision_origin(decision),
                    });
                }
                let parent = attachments.above(thread).last();
                let project = parent.unwrap_or(thread).project.as_deref().map_or_else(
                    || "No project".to_owned(),
                    |id| {
                        agent.project().recoverable(id).map_or_else(
                            || "Project unavailable".into(),
                            |p| rows::project_name(p, &agent.project().saved),
                        )
                    },
                );
                let owner = rows::row_title_or_untitled(&thread.title);
                let mut source = if let Some(parent) = parent {
                    format!("{project} · {}", rows::row_title_or_untitled(&parent.title))
                } else {
                    project
                };
                let title = if let ActivityTarget::Request(link) = target {
                    let (index, request) = thread
                        .pending
                        .iter()
                        .enumerate()
                        .find(|(_, request)| request.link == *link)?;
                    source.push_str(if parent.is_some() { " › " } else { " · " });
                    source.push_str(&owner);
                    let title = match (request.title.is_empty(), link.share) {
                        (true, true) => "Share request".to_owned(),
                        (true, false) => "Request".to_owned(),
                        _ => request.title.clone(),
                    };
                    if thread.pending.len() > 1 {
                        format!("Request {} · {title}", index + 1)
                    } else {
                        title
                    }
                } else {
                    if let Some(outcome) = target.outcome() {
                        let _ = write!(source, " · {}", rows::result_label(outcome));
                    }
                    owner
                };
                Some(Choice {
                    target: target.clone(),
                    title,
                    source,
                })
            })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            return;
        }
        choices.sort_by(|a, b| {
            let left = a.target.decision(threads[a.target.thread()]);
            let right = b.target.decision(threads[b.target.thread()]);
            left.map(Decision::order).cmp(&right.map(Decision::order))
        });
        let harness = |choice: &Choice| {
            threads[choice.target.thread()]
                .harness_name
                .as_deref()
                .filter(|s| !s.is_empty())
        };
        let shared = shared_sources(&choices, |_| None);
        let identifiers = shared_sources(&choices, harness);
        let hints = rows::thread_hints(agent, crowbar_ui::time_format::current(cx));
        for choice in &mut choices {
            if choice.target.decision(threads[choice.target.thread()]).is_some() {
                continue;
            }
            if let Some(hint) = hints.get(choice.target.thread()) {
                let label = match choice.target {
                    ActivityTarget::Holder(_) | ActivityTarget::Thread(..) | ActivityTarget::Finished(..) => {
                        &mut choice.title
                    }
                    ActivityTarget::Request(_) | ActivityTarget::Decision(_) => &mut choice.source,
                };
                let _ = write!(label, " #{}", hint.number);
            }
        }
        for i in shared {
            let choice = &mut choices[i];
            if let Some(name) = harness(choice) {
                choice.source = format!("{} · {name}", choice.source);
            }
        }
        for i in identifiers {
            let choice = &mut choices[i];
            choice.source = format!("{} · {}", choice.source, choice.target.thread());
        }
        for choice in &mut choices {
            if let ActivityTarget::Request(link) = &choice.target
                && choice.target.decision(threads[choice.target.thread()]).is_none()
            {
                let _ = write!(choice.source, " · Turn {}", link.turn);
            }
        }
        if !state.list_view() {
            self.remember_place(Some(w), cx);
        }
        self.put_away_header_menus(w, cx);
        self.dispatch_intent(AgentIntent::ThreadCovered(true), w, cx);
        self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        let previous = if self.stop_focus().focused(w).is_some() {
            None
        } else {
            self.navigation().chooser_origin(w, cx)
        };
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        self.navigation_mut().chooser = Some(Chooser {
            kind,
            choices,
            index: 0,
            scroll: ScrollHandle::new(),
            focus,
            previous,
        });
        cx.notify();
    }

    pub(in crate::drawer) fn request_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.navigation().machine.is_some() {
            return self.machine_key(key, w, cx);
        }
        let Some(chooser) = &mut self.navigation_mut().chooser else {
            return false;
        };
        let last = chooser.choices.len() - 1;
        let previous = chooser.index;
        match key {
            "escape" => return self.dismiss_requests(w, cx),
            "up" => chooser.index = chooser.index.saturating_sub(1),
            "down" => chooser.index = (chooser.index + 1).min(last),
            "home" => chooser.index = 0,
            "end" => chooser.index = last,
            _ => return true,
        }
        chooser.scroll.scroll_to_item(chooser.index);
        if chooser.index != previous {
            self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn activity_button(
        &self,
        kind: Kind,
        targets: &[ActivityTarget],
        scope: Scope<'_>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let global = matches!(scope, Scope::All);
        let status = !matches!(scope, Scope::Project(..));
        let (id, owner) = match scope {
            Scope::All => (kind.name(), None),
            Scope::Project(id, name) => (id, Some(name)),
            Scope::Folder(path, _) => ("folder-activity", Some(path)),
        };
        let count = kind.count(targets.iter());
        let enabled = count > 0 && self.model.read(cx).agent.state().connected();
        let updates = kind == Kind::Unread && targets.iter().any(|t| t.outcome() != Some(&ThreadState::Done));
        let label = match (kind, count) {
            (_, 0) if global => kind.empty().into(),
            (_, 0) => "Resolved".into(),
            (Kind::Held, _) => format!("{count} on hold"),
            (Kind::Unread, 1) if global && updates => "1 update".into(),
            (Kind::Unread, _) if global && updates => format!("{count} updates"),
            (Kind::Unread, 1) if global => "1 new reply".into(),
            (Kind::Unread, _) if global => format!("{count} new replies"),
            (Kind::Failed, 1) if global => "1 new failure".into(),
            (Kind::Failed, _) if global => format!("{count} new failures"),
            _ => format!("{count} {}", kind.name()),
        };
        let mut name = if count == 0 {
            kind.empty().to_string()
        } else if kind == Kind::Held {
            if count == 1 {
                "Open thread with a result on hold".to_string()
            } else {
                format!("Open {count} threads with results on hold")
            }
        } else if global && matches!(kind, Kind::Failed | Kind::Unread) {
            format!("Open {label}")
        } else {
            let unit = match (kind, count) {
                (Kind::Waiting, 1) => "request",
                (Kind::Waiting, _) => "requests",
                (_, 1) => "thread",
                _ => "threads",
            };
            format!("Open {label} {unit}")
        };
        if let Some(owner) = owner {
            name.push_str(" in ");
            name.push_str(owner);
        }
        let project_wait = count > 0 && kind == Kind::Waiting && matches!(scope, Scope::Project(..));
        let label = if project_wait { format!("{label} here") } else { label };
        let ink = match kind {
            Kind::Waiting | Kind::Held => p.warning(),
            Kind::Working => p.focus,
            Kind::Queued => p.text,
            Kind::Stopping => p.muted,
            Kind::Failed => p.danger(),
            Kind::Unread if updates => p.text,
            Kind::Unread | Kind::Finished => p.success(),
        };
        let shortcut = global && kind == Kind::Waiting;
        let other = if let Scope::Folder(_, activity) = scope {
            Kind::LIVE
                .into_iter()
                .filter(|k| *k != kind && !k.targets(activity).is_empty())
                .map(|k| format!("{} {}", k.targets(activity).len(), k.name()))
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            String::new()
        };
        let tip = if shortcut {
            format!("{name} (Ctrl+Shift+L)")
        } else if !other.is_empty() {
            format!("{name}\n{other}")
        } else {
            name.clone()
        };
        div()
            .id(SharedString::from(id.to_owned()))
            .role(Role::Button)
            .aria_label(name)
            .when(!other.is_empty(), |r| r.aria_description(other))
            .aria_disabled(!enabled)
            .relative()
            .tab_index(0)
            .flex_none()
            .h(p.grow(25.))
            .px(px(5.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .gap(px(4.))
            .when(count > 0, |r| {
                r.when(!project_wait, |r| r.bg(rgb(style::mix(p.canvas, ink, 0.11))))
                    .text_color(rgb(ink))
                    .when(kind == Kind::Waiting && !project_wait, |r| {
                        r.child(p.icon(crowbar_ui::Icon::Clock, ink, 13.).flex_none())
                    })
                    .when(kind == Kind::Working, |r| r.child(style::state_dot(ink)))
            })
            .when(count == 0, |r| r.text_color(rgb(p.muted)))
            .focus(style::button_focus(p))
            .when(shortcut, |r| r.aria_keyshortcuts("Control+Shift+L"))
            .when(enabled && !self.navigation().choosing_request(), |r| {
                let hint = style::Tip::new(tip, p).live(SharedString::from(format!("{id}-tip")), window, cx);
                r.tooltip(move |_, _| hint.clone().into())
            })
            .when(enabled, |r| {
                r.cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::mix(p.canvas, ink, 0.22))))
            })
            .child(
                div()
                    .id(SharedString::from(format!("{id}-count")))
                    .role(if status { Role::Status } else { Role::Label })
                    .aria_label(label.clone())
                    .child(label),
            )
            .when(enabled, |r| {
                r.child(
                    p.icon(
                        if targets.len() == 1 {
                            crowbar_ui::Icon::ArrowRight
                        } else {
                            crowbar_ui::Icon::ChevronDown
                        },
                        ink,
                        12.,
                    )
                    .flex_none(),
                )
            })
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .when(enabled, |button| {
                let targets: Rc<[ActivityTarget]> = targets.into();
                let pressed = targets.clone();
                let button = button.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, _| {
                        this.navigation_mut().pressed_activity = Some((kind, pressed.clone()));
                    }),
                );
                activate_with_source(
                    button,
                    move |this, keyboard, w, cx| {
                        let pressed = this.navigation_mut().pressed_activity.take();
                        if keyboard || pressed.is_some_and(|(key, shown)| key == kind && shown == targets) {
                            this.show_activity(kind, &targets, w, cx);
                        }
                    },
                    cx,
                )
            })
    }

    pub(in crate::drawer) fn draft_folder_activity(
        &mut self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let state = &controller.state;
        let folder = match &controller.work_place.as_ref()?.workspace {
            place if place.place == DraftPlace::Folder => &place.folder,
            _ => return None,
        };
        if !state.connected() || state.no_harness() {
            return None;
        }
        let activity = rows::Activity::live(
            state.threads().iter().filter(|thread| thread.cwd == *folder),
            &controller.stopping,
        );
        let held = self
            .navigation()
            .folder_focus
            .as_ref()
            .and_then(|(kind, focus)| self.navigation().keeps_focus(focus, window).then_some(*kind));
        let kind = held.or_else(|| Kind::LIVE.into_iter().find(|kind| !kind.targets(&activity).is_empty()))?;
        let (previous, focus) = self
            .navigation_mut()
            .folder_focus
            .get_or_insert_with(|| (kind, cx.focus_handle().tab_stop(true)));
        *previous = kind;
        let focus = focus.clone();
        let path = display_folder_path(folder, controller.project.browse_home.as_deref());
        Some(
            self.activity_button(
                kind,
                kind.targets(&activity),
                Scope::Folder(&path, &activity),
                p,
                window,
                cx,
            )
            .track_focus(&focus)
            .child(tracked(&self.frame, "folder-activity".into(), false)),
        )
    }

    fn stop_all_button(&self, id: &'static str, enabled: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let scope = "Stop work in all threads and clear queued messages";
        div()
            .id(id)
            .role(Role::Button)
            .aria_label("Stop all work")
            .aria_keyshortcuts("Meta+Escape")
            .aria_description(if enabled { scope } else { "No work to stop" })
            .aria_disabled(!enabled)
            .relative()
            .flex_none()
            .px(px(7.))
            .h(p.grow(26.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .flex()
            .items_center()
            .gap(px(4.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if enabled { p.text } else { p.muted }))
            .when(enabled, |s| {
                s.cursor_pointer()
                    .bg(rgb(style::stop_fill(p)))
                    .hover(move |s| s.bg(rgb(style::mix(p.canvas, p.danger(), 0.16))))
            })
            .when(enabled && !self.navigation().choosing_request(), |s| {
                s.tooltip(move |_, cx| cx.new(|_| style::Tip::new(scope, p)).into())
            })
            .child(
                div()
                    .size(px(8.))
                    .rounded(px(2.))
                    .bg(rgb(if enabled { p.danger() } else { p.muted })),
            )
            .child("Stop all")
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .when(enabled, |button| {
                activate_button(
                    button,
                    |this, w, cx| {
                        this.dispatch_intent(AgentIntent::StopAllFromMark, w, cx);
                    },
                    cx,
                )
            })
    }

    pub(super) fn search_activity(&self, p: Palette, w: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let agent = &self.model.read(cx).agent;
        let active = rows::Activity::live(agent.state().threads(), agent.stopping_threads());
        if !agent.state().connected() || !active.has_live_work() {
            return None;
        }
        let waiting = (!active.waiting.is_empty()).then(|| {
            self.activity_button(Kind::Waiting, &active.waiting, Scope::All, p, w, cx)
                .child(tracked(&self.frame, "search-waiting".into(), false))
        });
        Some(
            div()
                .flex_none()
                .w_full()
                .pt(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .text_size(p.interface.px(style::SMALL))
                .children(waiting)
                .child(div().flex_1())
                .child(self.stop_all_button("search-stop", true, p, cx).child(tracked(
                    &self.frame,
                    "search-stop".into(),
                    false,
                ))),
        )
    }

    pub(in crate::drawer) fn activity_strip(
        &mut self,
        controller: &AgentRenderSnapshot,
        gutter: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<Div>, Option<Div>) {
        let returning = self
            .navigation_mut()
            .sidebar_return
            .take_if(|focus| matches!(focus, position::SidebarFocus::Activity(_)));
        if !controller.state.connected() || controller.state.no_harness() {
            self.navigation_mut().clear_activity();
            return (None, None);
        }
        let activity = rows::Activity::in_list(controller, &mut self.navigation_mut().observed_work);
        let enabled = activity.has_live_work();
        let results = !activity.failed.is_empty() || !activity.unread.is_empty() || !activity.held.is_empty();
        let hold = self.navigation().activity_height.get() > px(0.) && self.navigation().pointer.is_some();
        let keep_stop = self
            .navigation()
            .stop_all_focus
            .as_ref()
            .is_some_and(|focus| self.navigation().keeps_focus(focus, window));
        if !enabled
            && !results
            && !hold
            && !keep_stop
            && !self
                .navigation()
                .activity_focus
                .iter()
                .flatten()
                .any(|focus| self.navigation().keeps_focus(focus, window))
        {
            self.navigation_mut().clear_activity();
            return (None, None);
        }
        let height = self.navigation().activity_height.clone();
        let minimum = if hold { height.get().max(px(34.)) } else { px(34.) };
        let activity_line = || {
            div()
                .relative()
                .flex_none()
                .min_h(p.grow(34.))
                .w_full()
                .pl(px(gutter))
                .pr(px(gutter - 8.))
                .py(px(4.))
                .flex()
                .items_start()
                .gap(px(6.))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
        };
        let counts = || {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(6.))
                .gap_y(px(4.))
        };
        let mut buttons = Vec::new();
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let targets = kind.targets(&activity);
            let focus = self.navigation_mut().activity_focus[i]
                .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
                .clone();
            if !targets.is_empty() && matches!(returning, Some(position::SidebarFocus::Activity(id)) if id == kind) {
                window.focus(&focus, cx);
            }
            if !targets.is_empty() || self.navigation().keeps_focus(&focus, window) {
                buttons.push(
                    self.activity_button(kind, targets, Scope::All, p, window, cx)
                        .track_focus(&focus)
                        .child(tracked(&self.frame, kind.name().into(), false)),
                );
            }
        }
        if buttons.is_empty() && !keep_stop {
            buttons.push(
                div()
                    .id("list-work-ended")
                    .role(Role::Status)
                    .aria_label("No active work")
                    .h(p.grow(25.))
                    .flex()
                    .items_center()
                    .child("No active work"),
            );
        }
        let stop = self
            .navigation_mut()
            .stop_all_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let above = self.navigation_mut().activity_above_list(buttons.len(), window);
        let extra = if above > 0 {
            buttons.split_off(above)
        } else {
            Vec::new()
        };
        let line = activity_line().child(counts().children(buttons));
        let strip = line.when(enabled || keep_stop, |line| {
            line.child(
                self.stop_all_button("agent-stop-all", enabled, p, cx)
                    .track_focus(&stop)
                    .child(tracked(&self.frame, "stop-all".into(), false)),
            )
        });
        if self.navigation().activity_below && above == 0 {
            return (None, Some(strip));
        }
        let upper = strip.min_h(minimum).child(
            canvas(move |bounds, _, _| height.set(bounds.size.height), |_, (), _, _| {})
                .absolute()
                .size_full(),
        );
        let lower = (!extra.is_empty()).then(|| activity_line().child(counts().children(extra)));
        (Some(upper), lower)
    }

    pub(in crate::drawer) fn request_layer(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        if self.navigation().machine.is_some() {
            return self.machine_layer(p, window, cx);
        }
        let chooser = self.navigation().chooser.as_ref()?;
        let viewport = window.viewport_size();
        let kind = chooser.kind;
        let list_name = match kind {
            Kind::Waiting => "Waiting requests",
            _ => kind.heading(),
        };
        let mut list = div()
            .id("agent-requests")
            .role(Role::List)
            .aria_label(list_name)
            .track_scroll(&chooser.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.));
        let activity = kind.current(&self.model.read(cx).agent, chooser.choices.iter().map(|c| &c.target));
        let active: HashSet<_> = kind.targets(&activity).iter().collect();
        let threads: HashMap<_, _> = controller
            .state
            .threads()
            .iter()
            .map(|row| (row.thread.as_str(), row))
            .collect();
        let remaining = kind.count(
            chooser
                .choices
                .iter()
                .map(|choice| &choice.target)
                .filter(|target| active.contains(target)),
        );
        let mut previous_group = None;
        for (index, choice) in chooser.choices.iter().enumerate() {
            let target = &choice.target;
            let outstanding = active.contains(target);
            let available = controller.state.connected() && outstanding;
            let selected = chooser.index == index;
            let status = if !controller.state.connected() {
                "Offline"
            } else if !outstanding {
                match kind {
                    Kind::Waiting => "No longer waiting",
                    Kind::Held => "No result on hold",
                    Kind::Working => "No longer working",
                    Kind::Stopping => "No longer stopping",
                    Kind::Queued => "No longer queued",
                    Kind::Failed | Kind::Unread => "No longer listed",
                    Kind::Finished => "Result changed",
                }
            } else {
                &choice.title
            };
            let decision = threads
                .get(target.thread())
                .and_then(|row| target.decision(row))
                .filter(|_| available);
            let group = decision.map(|d| (&d.project, d.goal.as_ref().map(|g| &g.goal)));
            let separate = index > 0 && previous_group != group;
            previous_group = group;
            let (id, mut description, identity) = match target {
                ActivityTarget::Decision(link) => (
                    decision_control(link),
                    choice.source.clone(),
                    format!("{} · {}", link.thread, link.target.identity().1),
                ),
                ActivityTarget::Request(link) => (
                    control_id(link),
                    choice.source.clone(),
                    format!("{} · {}", link.thread, link.request),
                ),
                ActivityTarget::Holder(thread)
                | ActivityTarget::Thread(thread, _)
                | ActivityTarget::Finished(thread, _) => (
                    format!("{}:{thread}", kind.name()),
                    if available {
                        choice.source.clone()
                    } else {
                        format!("{} · {}", choice.title, choice.source)
                    },
                    thread.clone(),
                ),
            };
            if let Some(decision) = decision {
                let context = rows::decision_context(decision, &controller.project);
                description = format!("{context}\n{}\n{}", choice.source, decision.consequence());
            }
            let label = format!("{status}, {description}");
            let title = div()
                .w_full()
                .text_size(p.interface.px(style::UI))
                .text_color(rgb(if available { p.text } else { p.muted }))
                .font_weight(FontWeight::MEDIUM);
            let title = if decision.is_some() {
                title.whitespace_normal().child(status.to_owned())
            } else if available {
                let title = title.text_ellipsis();
                title.child(style::clipped_text(one_line(status).into(), label.clone().into(), p))
            } else {
                title.child(status.to_owned())
            };
            let click = target.clone();
            list = list.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_disabled(!available)
                    .aria_selected(selected)
                    .when(separate, |row| row.mt(px(8.)))
                    .when(selected, |row| row.track_focus(&chooser.focus))
                    .aria_description(format!("{} of {} · {identity}", index + 1, chooser.choices.len()))
                    .relative()
                    .flex_none()
                    .w_full()
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .when(selected, |r| r.border_color(rgb(p.focus)))
                    .px(px(9.))
                    .py(px(7.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when(selected, |row| row.bg(rgb(style::hover_fill(p))))
                    .when(available, |row| {
                        row.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    })
                    .child(title)
                    .child(
                        div()
                            .w_full()
                            .text_size(p.interface.px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .whitespace_normal()
                            .child(description),
                    )
                    .child(tracked(&self.frame, id, false))
                    .when(available, |button| {
                        activate_button(
                            button,
                            move |this, w, cx| {
                                if let Some(chooser) = &mut this.navigation_mut().chooser {
                                    chooser.index = index;
                                    this.open_activity(kind, &click, w, cx);
                                    cx.notify();
                                }
                            },
                            cx,
                        )
                    }),
            );
        }
        let heading = if !controller.state.connected() {
            if kind == Kind::Waiting {
                "Requests offline".into()
            } else {
                "Threads offline".into()
            }
        } else if remaining == 0 {
            kind.empty().into()
        } else {
            format!("{} · {remaining}", kind.heading())
        };
        let panel = div()
            .id("request-chooser")
            .role(Role::Dialog)
            .aria_label(kind.heading())
            .w((viewport.width - px(24.)).min(px(420.)))
            .max_h(viewport.height - px(48.))
            .p(px(10.))
            .rounded(px(style::RADIUS_L))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .bg(rgb(p.elevated()))
            .text_color(rgb(p.text))
            .flex()
            .flex_col()
            .gap(px(6.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(p.interface.px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .id("remaining-requests")
                            .role(Role::Status)
                            .aria_label(heading.clone())
                            .child(heading),
                    )
                    .child(
                        style::icon_button(
                            "close-waiting",
                            "close",
                            format!("Close {}", list_name.to_lowercase()),
                            true,
                            p,
                        )
                        .child(tracked(&self.frame, "close-waiting".into(), false))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.dismiss_requests(w, cx);
                        })),
                    ),
            )
            .child(list);
        Some(
            deferred(
                div()
                    .id("request-backdrop")
                    .absolute()
                    .inset_0()
                    .size_full()
                    .occlude()
                    .bg(rgba(0x00000033))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            w.prevent_default();
                            this.dismiss_requests(w, cx);
                        }),
                    )
                    .child(takes_presses(&self.frame))
                    .child(panel),
            )
            .with_priority(3),
        )
    }
}
