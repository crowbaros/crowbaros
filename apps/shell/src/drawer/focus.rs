// SPDX-License-Identifier: MIT
use super::AgentSurface;
use crate::agent::types::{Attachments, ThreadSummary};
use crate::agent::{AgentState, PendingAskKind, PendingAskSnapshot};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

pub(super) fn activate_button(
    button: Stateful<Div>,
    activate: impl Fn(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>) + 'static,
    cx: &Context<AgentSurface>,
) -> Stateful<Div> {
    let view = cx.weak_entity();
    crowbar_ui::bind_activate(button, true, move |w, cx| {
        let _ = view.update(cx, |this, cx| activate(this, w, cx));
    })
}

pub(super) fn activate_with_source(
    button: Stateful<Div>,
    activate: impl Fn(&mut AgentSurface, bool, &mut Window, &mut Context<AgentSurface>) + Clone + 'static,
    cx: &Context<AgentSurface>,
) -> Stateful<Div> {
    let key = activate.clone();
    button
        .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
            if !event.is_keyboard() {
                activate(this, false, w, cx);
            }
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
            if crowbar_ui::is_activate_key(event) {
                cx.stop_propagation();
                key(this, true, w, cx);
            }
        }))
}

pub(super) fn activate_once(
    button: Stateful<Div>,
    activate: impl Fn(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>) + Clone + 'static,
    cx: &Context<AgentSurface>,
) -> Stateful<Div> {
    let click = activate.clone();
    button
        .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
            if !event.is_keyboard() && event.click_count() <= 1 {
                click(this, w, cx);
            }
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
            if crowbar_ui::is_activate_key(event) {
                cx.stop_propagation();
                activate(this, w, cx);
            }
        }))
}

pub(super) struct TaskFocus {
    pub(super) parent: String,
    pub(super) child: String,
    pub(super) control: String,
    pub(super) handle: FocusHandle,
    pub(super) pending: bool,
}

impl TaskFocus {
    pub(super) fn keep_way_back(saved: &mut Vec<Self>, state: &AgentState) {
        let Some(front) = state.thread().filter(|_| !saved.is_empty()) else {
            saved.clear();
            return;
        };
        let threads = state.threads();
        let attachments = Attachments::of(threads);
        let leads_to = |child: &str, below: &str| {
            child == below
                || threads
                    .iter()
                    .find(|thread| thread.thread == below)
                    .is_some_and(|thread| attachments.is_under(thread, child))
        };
        let mut below = front.to_owned();
        let mut kept: Vec<_> = std::mem::take(saved)
            .into_iter()
            .rev()
            .filter(|level| {
                let resting = level.parent == front && !state.list_view();
                let keep = resting || level.pending && leads_to(&level.child, &below);
                if keep {
                    below.clone_from(&level.parent);
                }
                keep
            })
            .collect();
        kept.reverse();
        *saved = kept;
    }
}

pub(super) struct ClosingNotice {
    pub(super) thread: String,
    pub(super) revision: String,
    pub(super) since: std::time::Instant,
    pub(super) panel: FocusHandle,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct StopControl {
    thread: Option<String>,
    element: String,
    control: String,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct ListedWork {
    turns: BTreeSet<(String, u64)>,
    queued: BTreeSet<(String, u64)>,
}

impl ListedWork {
    pub(super) fn current(threads: &[ThreadSummary], owner: Option<&str>) -> Self {
        let mut work = Self::default();
        let attachments = Attachments::of(threads);
        for thread in threads
            .iter()
            .filter(|thread| !thread.archived && (thread.working || thread.waiting || thread.queued))
        {
            if let Some(id) = owner
                && id != thread.thread
                && !attachments.is_under(thread, id)
            {
                continue;
            }
            if thread.working || thread.waiting {
                work.turns.insert((thread.thread.clone(), thread.turns));
            }
            if thread.queued {
                work.queued.insert((thread.thread.clone(), thread.turns));
            }
        }
        work
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct StopWork {
    turn: Option<u64>,
    tasks: BTreeSet<(String, String, i64)>,
    listed: ListedWork,
}

impl StopWork {
    fn current(state: &crate::agent::AgentState, threads: &[ThreadSummary]) -> Self {
        let tasks = state
            .active_tasks()
            .filter(|task| !task.independent)
            .map(|task| (task.group.clone(), task.id.clone(), task.started))
            .collect();
        Self {
            turn: state.current_turn(),
            tasks,
            listed: state
                .thread()
                .map_or_else(ListedWork::default, |id| ListedWork::current(threads, Some(id))),
        }
    }
}

#[derive(Clone)]
pub(super) struct StopTarget {
    control: StopControl,
    work: StopWork,
}

#[derive(Default)]
pub(super) struct StopFocus(RefCell<HashMap<StopControl, (StopWork, FocusHandle)>>);

impl StopFocus {
    pub(super) fn retain_visible(&mut self, w: &Window) {
        self.0.get_mut().retain(|_, (_, handle)| handle.is_rendered(w));
    }

    pub(super) fn button(
        &self,
        state: &crate::agent::AgentState,
        threads: &[ThreadSummary],
        element: &str,
        control: &str,
        cx: &App,
    ) -> FocusHandle {
        let control = StopControl {
            thread: state.thread().map(str::to_owned),
            element: element.into(),
            control: control.into(),
        };
        let mut buttons = self.0.borrow_mut();
        let (current, handle) = buttons
            .entry(control)
            .or_insert_with(|| (StopWork::default(), cx.focus_handle().tab_stop(true)));
        *current = StopWork::current(state, threads);
        handle.clone()
    }

    pub(super) fn focused(&self, w: &Window) -> Option<StopTarget> {
        self.0.borrow().iter().find_map(|(control, (work, handle))| {
            handle.is_focused(w).then(|| StopTarget {
                control: control.clone(),
                work: work.clone(),
            })
        })
    }

    pub(super) fn resolve(&self, target: &StopTarget) -> Option<FocusHandle> {
        let buttons = self.0.borrow();
        let (work, handle) = buttons.get(&target.control)?;
        (*work == target.work).then(|| handle.clone())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum DecisionButton {
    Choice(usize),
    Decline,
    ShowWindow,
    CustomAnswer,
    Previous,
    Submit,
    OpenLink,
    Reveal(usize),
}

pub(super) struct DecisionFocus {
    pub(super) shown: Arc<PendingAskSnapshot>,
    pub(super) panel: FocusHandle,
    pub(super) back: FocusHandle,
    pub(super) secret: Option<super::secret::SecretForm>,
    pub(super) threads: Option<super::thread_choice::ThreadForm>,
    pub(super) note: Option<super::notes::NoteForm>,
    pub(super) heading: FocusHandle,
    pub(super) review: FocusHandle,
    pub(super) details: FocusHandle,
    buttons: RefCell<HashMap<DecisionButton, FocusHandle>>,
    displayed: Option<std::rc::Rc<Cell<bool>>>,
}

impl DecisionFocus {
    pub(super) fn new(shown: Arc<PendingAskSnapshot>, cx: &mut App) -> Self {
        Self {
            shown,
            panel: cx.focus_handle(),
            back: cx.focus_handle().tab_stop(true),
            secret: None,
            threads: None,
            note: None,
            heading: cx.focus_handle().tab_stop(true),
            review: cx.focus_handle().tab_stop(true),
            details: cx.focus_handle().tab_stop(true),
            buttons: RefCell::default(),
            displayed: None,
        }
    }

    pub(super) fn button(&self, key: DecisionButton, cx: &App) -> FocusHandle {
        self.buttons
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub(super) fn form_focused(&self, window: &Window, cx: &App) -> bool {
        self.panel.contains_focused(window, cx) && !self.back.is_focused(window)
    }

    pub(super) fn has_form(&self) -> bool {
        self.secret.is_some() || self.threads.is_some() || self.note.is_some()
    }

    pub(super) fn focused_button(&self, window: &Window) -> Option<DecisionButton> {
        self.buttons
            .borrow()
            .iter()
            .find_map(|(&key, handle)| handle.is_focused(window).then_some(key))
    }

    pub(super) fn same_panel(&self, ask: &PendingAskSnapshot) -> bool {
        match (&self.shown.kind, &ask.kind) {
            (PendingAskKind::Question(before), PendingAskKind::Question(now)) => {
                self.shown.link == ask.link
                    && before.question_index == now.question_index
                    && before.question_count == now.question_count
                    && before.active_question == now.active_question
            }
            _ => self.shown.same_request(ask),
        }
    }

    pub(super) fn show_choices(&mut self, visible: bool, was_visible: bool, window: &Window) {
        if !visible {
            self.displayed = None;
        } else if !was_visible || self.displayed.is_none() {
            let displayed = Rc::new(Cell::new(false));
            self.displayed = Some(displayed.clone());
            window.on_next_frame(move |_, _| displayed.set(true));
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.displayed.as_ref().is_some_and(|displayed| displayed.get())
    }
}

impl AgentSurface {
    pub(super) fn decision_button(&self, button: Stateful<Div>, key: DecisionButton, cx: &App) -> Stateful<Div> {
        button.when_some(self.decision_focus(), |b, focus| b.track_focus(&focus.button(key, cx)))
    }

    pub(super) fn scrolling_decision_button(
        &self,
        button: Stateful<Div>,
        key: DecisionButton,
        scroll: &ScrollHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let target = self.decision_focus().map(|focus| focus.button(key, cx));
        let (button, focus) = track_picker_focus_with(button, target.as_ref(), window, cx);
        button.when(focus.reveal, |b| b.child(reveal_picker_row(&[scroll])))
    }
}

#[derive(Default)]
pub(super) struct PickerFocus {
    pub(super) focused: bool,
    pub(super) reveal: bool,
}

pub(super) fn track_picker_focus(
    button: Stateful<Div>,
    window: &mut Window,
    cx: &mut App,
) -> (Stateful<Div>, PickerFocus) {
    track_picker_focus_with(button, None, window, cx)
}

pub(super) fn track_picker_focus_with(
    button: Stateful<Div>,
    target: Option<&FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> (Stateful<Div>, PickerFocus) {
    let Some(id) = Element::id(&button) else {
        return (button, PickerFocus::default());
    };
    let state = window.use_keyed_state(id, cx, |_, cx| {
        (cx.focus_handle().tab_stop(true), std::cell::Cell::new(None))
    });
    let (focus, previous) = state.read(cx);
    let focus = target.unwrap_or(focus);
    let size = focus.is_focused(window).then(|| window.viewport_size());
    (
        button.track_focus(focus),
        PickerFocus {
            focused: size.is_some(),
            reveal: previous.replace(size) != size && size.is_some(),
        },
    )
}

pub(super) fn reveal_on_focus(
    button: Stateful<Div>,
    scrolls: &[&ScrollHandle],
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let (button, focus) = track_picker_focus(button, window, cx);
    button.when(focus.reveal, |d| d.child(reveal_picker_row(scrolls)))
}

pub(super) fn reveal_picker_row(scrolls: &[&ScrollHandle]) -> Canvas<()> {
    reveal_row(scrolls, false, || true)
}

pub(super) fn reveal_chosen_row(
    scroll: &ScrollHandle,
    place: usize,
    seen: std::rc::Rc<Cell<Option<(usize, Pixels)>>>,
) -> Canvas<()> {
    let list = scroll.clone();
    reveal_row(&[scroll], false, move || {
        let now = Some((place, list.bounds().size.height));
        seen.replace(now) != now
    })
}

pub(super) fn reveal_labeled_input(scroll: &ScrollHandle) -> Canvas<()> {
    reveal_row(&[scroll], true, || true)
}

pub(super) fn reveal_group(
    group: Stateful<Div>,
    focused: bool,
    note: &str,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let Some(id) = Element::id(&group) else {
        return group;
    };
    let seen = window.use_keyed_state(id, cx, |_, _| Cell::new(None));
    let shown = focused.then(|| (window.viewport_size(), gpui::hash(&note)));
    let reveal = seen.read(cx).replace(shown) != shown && focused;
    group
        .relative()
        .when(reveal, |group| group.child(reveal_picker_row(&[scroll])))
}

fn reveal_row(scrolls: &[&ScrollHandle], prefer_bottom: bool, moved: impl FnOnce() -> bool + 'static) -> Canvas<()> {
    let scrolls = scrolls.iter().copied().cloned().collect::<Vec<_>>();
    canvas(
        move |mut target, window, _| {
            if !moved() {
                return;
            }
            for scroll in scrolls {
                let clip = scroll.bounds();
                let top = clip.top() + px(2.);
                let bottom = clip.bottom() - px(2.);
                let oversized = target.size.height > bottom - top;
                let dy = if oversized && prefer_bottom {
                    bottom - target.bottom()
                } else if target.top() < top || oversized {
                    top - target.top()
                } else if target.bottom() > bottom {
                    bottom - target.bottom()
                } else {
                    continue;
                };
                let old = scroll.offset().y;
                let y = (old + dy).clamp(-scroll.max_offset().y, px(0.));
                if y != old {
                    scroll.set_offset(point(px(0.), y));
                    target.origin.y += y - old;
                    window.request_animation_frame();
                }
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Where the keyboard goes in the header menu of a narrow drawer: its More
/// button, its items in the order they are listed, and whether the menu
/// came up from More, which the keyboard then returns to.
pub(super) struct HeaderMenuFocus {
    pub(super) more: FocusHandle,
    pub(super) items: [FocusHandle; 4],
    pub(super) from_more: std::cell::Cell<bool>,
}

impl HeaderMenuFocus {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            more: cx.focus_handle().tab_stop(true),
            items: [(); 4].map(|()| cx.focus_handle().tab_stop(true)),
            from_more: std::cell::Cell::new(false),
        }
    }

    /// The item the keyboard steps to from where it is, among those that
    /// can be taken: the first or the last when it is outside the menu, and
    /// around the ends.
    pub(super) fn step(&self, takes: [bool; 4], forward: bool, window: &Window) -> Option<FocusHandle> {
        let order: Vec<usize> = (0..self.items.len()).filter(|&i| takes[i]).collect();
        let at = order.iter().position(|&i| self.items[i].is_focused(window));
        let next = match at {
            Some(at) if forward => order[(at + 1) % order.len()],
            Some(at) => order[(at + order.len() - 1) % order.len()],
            None if forward => *order.first()?,
            None => *order.last()?,
        };
        Some(self.items[next].clone())
    }

    pub(super) fn item_focused(&self, window: &Window) -> bool {
        self.items.iter().any(|item| item.is_focused(window))
    }

    /// Whether the keyboard is on More or on one of the menu's items.
    pub(super) fn holds_keyboard(&self, window: &Window) -> bool {
        self.more.is_focused(window) || self.item_focused(window)
    }
}

pub(super) fn scroll_by_key(scroll: &ScrollHandle, key: &str, line: Pixels) -> bool {
    let offset = scroll.offset().y;
    let max = scroll.max_offset().y;
    let height = scroll.bounds().size.height;
    let page = if height > line { height - line } else { line };
    let next = match key {
        "home" => px(0.),
        "end" => -max,
        "up" => offset + line,
        "down" => offset - line,
        "pageup" => offset + page,
        "pagedown" => offset - page,
        _ => return false,
    };
    scroll.set_offset(point(px(0.), next.clamp(-max, px(0.))));
    true
}
