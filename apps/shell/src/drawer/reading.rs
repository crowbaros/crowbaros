// SPDX-License-Identifier: MIT
use super::AgentSurface;
use crate::agent::{AgentState, ReadingPlace};
use crowbar_protocol::lever::ForkPoint;
use crowbar_ui::Typeface;
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::Instant,
};

const FULL_THREAD_TURNS: usize = 16;
pub(super) const NEWEST_HEIGHT: f32 = 68.;
pub(crate) const TAIL_PIN_THRESHOLD_PX: f32 = 16.;

type TurnBounds = Vec<(u64, Bounds<Pixels>)>;
type MessageBounds = Vec<(ForkPoint, Bounds<Pixels>)>;

type MatchLine = Rc<Cell<Option<(ForkPoint, Bounds<Pixels>)>>>;

pub(super) struct Highlight {
    pub(super) range: Range<usize>,
    point: ForkPoint,
    line: MatchLine,
}

impl Highlight {
    pub(super) fn locate(&self, bounds: Bounds<Pixels>) {
        self.line.set(Some((self.point, bounds)));
    }
}

pub(crate) struct LiveTailEntry {
    pub(crate) handle: ScrollHandle,
    pub(crate) pinned: bool,
    pub(crate) last_fingerprint: u64,
    pub(crate) last_max_y: f32,
    pub(crate) mounted: bool,
}

impl Default for LiveTailEntry {
    fn default() -> Self {
        Self {
            handle: ScrollHandle::new(),
            pinned: true,
            last_fingerprint: 0,
            last_max_y: 0.0,
            mounted: false,
        }
    }
}

pub(crate) fn update_tail_pin(offset_y: f32, max_offset_y: f32) -> bool {
    if max_offset_y <= 0.0 {
        return true;
    }
    (max_offset_y + offset_y).max(0.0) <= TAIL_PIN_THRESHOLD_PX
}

#[derive(Default)]
pub(super) struct LiveMotion {
    pub(super) shimmer_start: Option<Instant>,
    pub(super) shimmer_task: Option<Task<()>>,
    pub(super) shimmer_rendered: Cell<bool>,
    pub(super) live_tails: Rc<RefCell<HashMap<String, LiveTailEntry>>>,
    pub(super) live_rows: RefCell<super::live_rows::LiveRows>,
}

#[derive(Default)]
pub(super) struct ScrollState {
    pub(super) list: super::thread_list::Navigation,
    pub(super) active: Reading,
    pub(super) beside: Reading,
    pub(super) changes: ScrollHandle,
    pub(super) change_turn: Option<u64>,
    pub(super) subagent: Reading,
    pub(super) subagent_id: Option<String>,
    pub(super) subagent_input: Option<super::subagent_input::SubagentInput>,
    pub(super) live_motion: LiveMotion,
    pub(super) composer_focused: bool,
    pub(super) guard_request_keys: bool,
    pub(super) stops: super::focus::StopFocus,
    pub(super) composer_tools: bool,
    pub(super) private_entry: Option<super::private_input::PrivateEntry>,
    pub(super) decision: Option<super::focus::DecisionFocus>,
    pub(super) task_focus: Vec<super::focus::TaskFocus>,
    pub(super) task_decision: Option<FocusHandle>,
    pub(super) retry_question: Option<FocusHandle>,
    pub(super) closing: Option<super::focus::ClosingNotice>,
    pub(super) workspace_feedback: super::WorkspaceFeedback,
    pub(super) workspace_previews: super::workspace_preview::Previews,
    pub(super) keyboard: bool,
    pub(super) pending_steps: Vec<fn(&mut Window, &mut App)>,
    pub(super) header_menu: Option<Rc<super::focus::HeaderMenuFocus>>,
    pub(super) viewport_height: Option<f32>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct ReadingColumn {
    pub(super) width: Pixels,
    pub(super) interface: Typeface,
    pub(super) mono: Typeface,
}

#[derive(Default, Clone)]
pub(super) struct Reading {
    pub(super) handle: ScrollHandle,
    pub(super) fade_top: bool,
    pub(super) show_newest: bool,
    list: Option<ListState>,
    align: Option<Rc<Alignment>>,
    full_position: Rc<Cell<Option<ListOffset>>>,
    thread: Option<String>,
    first: u64,
    column: Option<ReadingColumn>,
    height: Pixels,
    turns: Rc<RefCell<TurnBounds>>,
    messages: Rc<RefCell<MessageBounds>>,
    matched: MatchLine,
    #[cfg(test)]
    pub(super) built: Rc<std::cell::Cell<usize>>,
}

impl Reading {
    pub(super) fn open(thread: Option<&str>, at_end: bool) -> Self {
        let reading = Self {
            thread: thread.map(str::to_owned),
            ..Self::default()
        };
        if at_end {
            reading.to_bottom();
        }
        reading
    }

    pub(super) fn width(&self) -> Pixels {
        self.column.map_or(px(0.), |column| column.width)
    }

    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        self.list
            .as_ref()
            .map_or_else(|| self.handle.bounds(), ListState::viewport_bounds)
    }

    fn offset(&self) -> Pixels {
        self.list
            .as_ref()
            .map_or_else(|| self.handle.offset(), ListState::scroll_px_offset_for_scrollbar)
            .y
    }

    pub(super) fn is_list(&self) -> bool {
        self.list.is_some()
    }

    pub(super) fn virtualized(&self, thread: &str, turn: u64) -> bool {
        self.thread.as_deref() == Some(thread)
            && self.is_list()
            && !self.turns.borrow().iter().any(|(number, _)| *number == turn)
    }

    pub(super) fn rows(
        &self,
        surface: &AgentSurface,
        count: usize,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
        draw: impl Fn(&AgentSurface, Range<usize>, &mut Window, &mut Context<AgentSurface>) -> Div + 'static,
    ) -> Div {
        if count <= FULL_THREAD_TURNS {
            return draw(surface, 0..count, window, cx);
        }
        let row = move |surface: &AgentSurface, index, window: &mut Window, cx: &mut Context<AgentSurface>| {
            div().w_full().child(draw(surface, index..index + 1, window, cx))
        };
        let Some(state) = &self.list else {
            let position = self.full_position.clone();
            let handle = self.handle.clone();
            return div()
                .w_full()
                .flex()
                .flex_col()
                .children((0..count).map(|i| row(surface, i, window, cx).flex_none()))
                .on_children_prepainted(move |rows, _, _| {
                    let top = handle.bounds().top();
                    position.set(
                        rows.iter()
                            .enumerate()
                            .find(|(_, b)| b.bottom() > top)
                            .map(|(item_ix, b)| ListOffset {
                                item_ix,
                                offset_in_item: (top - b.top()).max(px(0.)),
                            }),
                    );
                });
        };
        let view = cx.entity().clone();
        let list_state = state.clone();
        let width = state.viewport_bounds().size.width;
        let turns = self.turns.clone();
        div()
            .size_full()
            .child(
                list(state.clone(), move |index, window, cx| {
                    view.update(cx, |surface, cx| row(surface, index, window, cx).into_any_element())
                })
                .size_full(),
            )
            .on_children_prepainted(move |_, _, _| {
                if list_state.viewport_bounds().size.width != width {
                    let visible = turns.borrow();
                    if let (Some((_, first)), Some((_, last))) = (visible.first(), visible.last()) {
                        let estimate = (last.bottom() - first.top()) / visible.len() as f32;
                        list_state.clone().with_uniform_item_height(estimate.max(px(1.)));
                    }
                }
            })
    }

    pub(super) fn track(&self, turn: u64, row: Div) -> impl IntoElement {
        #[cfg(test)]
        self.built.set(self.built.get() + 1);
        Turn {
            row: row.into_any_element(),
            number: turn,
            turns: self.turns.clone(),
            target: self.align.as_ref().filter(|a| a.turn == turn).cloned(),
        }
    }

    pub(super) fn align(&self) -> Option<Canvas<()>> {
        let target = self.align.clone();
        if target.is_none() && (self.thread.is_none() || self.is_list() || !self.near_bottom()) {
            return None;
        }
        let handle = self.handle.clone();
        Some(
            canvas(
                move |area, window, _| {
                    let Some(target) = &target else {
                        if area.size.height < handle.bounds().size.height {
                            handle.scroll_to_bottom();
                        }
                        return;
                    };
                    if let Some(layout) = target.layout.get() {
                        let bounds = window.layout_bounds(layout);
                        let top = match target.top {
                            AlignTop::Screen(top) => top,
                            AlignTop::Saved(place) => area.top() + distance(place, bounds),
                        };
                        handle.set_offset(point(px(0.), top - bounds.top()));
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(super) fn highlight(&self, point: ForkPoint, range: Range<usize>) -> Highlight {
        Highlight {
            point,
            range,
            line: self.matched.clone(),
        }
    }

    pub(super) fn check_anchor(&self, turn: u64) -> Canvas<()> {
        let matched = self.matched.clone();
        let point = ForkPoint {
            turn,
            message: crowbar_protocol::lever::ForkMessage::Message,
        };
        canvas(move |bounds, _, _| matched.set(Some((point, bounds))), |_, (), _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }

    pub(super) fn message(&self, point: ForkPoint, row: Div) -> Div {
        let messages = self.messages.clone();
        row.relative().child(
            canvas(
                move |bounds, _, _| messages.borrow_mut().push((point, bounds)),
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    pub(super) fn near_bottom(&self) -> bool {
        if let Some(list) = &self.list {
            return list.logical_scroll_top().item_ix == list.item_count()
                || list.max_offset_for_scrollbar().y + self.offset() <= px(2.);
        }
        self.handle.max_offset().y + self.handle.offset().y <= px(2.)
    }

    pub(super) fn position(&self, composer: bool) -> Option<(String, ReadingPlace)> {
        let top = self.bounds().top();
        let turns = self.turns.borrow();
        let &(turn, bounds) = turns.iter().find(|(_, b)| b.bottom() > top).or_else(|| turns.last())?;
        Some((
            self.thread.clone()?,
            ReadingPlace {
                message: None,
                offset: f32::from(self.offset()).round() as i32,
                turn,
                distance: f32::from(bounds.top() - top).round() as i32,
                height: f32::from(bounds.size.height).round() as i32,
                at_bottom: self.near_bottom(),
                composer,
            },
        ))
    }

    pub(super) fn to_bottom(&self) {
        if let Some(list) = &self.list {
            list.scroll_to_end();
        } else {
            self.handle.scroll_to_bottom();
        }
    }

    fn restore(&self, place: ReadingPlace) {
        let turns = self.turns.borrow();
        let message = place.message.and_then(|message| {
            let point = ForkPoint {
                turn: place.turn,
                message,
            };
            if let Some((p, line)) = self.matched.get()
                && p == point
            {
                let viewport = self.bounds();
                let margin = px(8.);
                let mut top = line.top() - (viewport.size.height * 0.2).min(px(96.));
                if let Some((_, row)) = self.messages.borrow().iter().find(|(p, row)| {
                    *p == point && row.contains(&line.origin) && row.size.height + margin * 2. <= viewport.size.height
                }) {
                    top = top
                        .min(row.top() - margin)
                        .max(row.bottom() + margin - viewport.size.height);
                }
                return Some(top - viewport.top());
            }
            self.messages
                .borrow()
                .iter()
                .find(|(p, _)| *p == point)
                .map(|(_, bounds)| bounds.top() - self.bounds().top() - px(8.))
        });
        let target = message.or_else(|| {
            turns
                .iter()
                .find(|(n, _)| *n == place.turn)
                .map(|(_, bounds)| bounds.top() - self.bounds().top() - distance(place, *bounds))
        });
        let y = if let Some(delta) = target {
            if let Some(list) = &self.list {
                list.scroll_by(delta);
                return;
            }
            self.handle.offset().y - delta
        } else {
            px(place.offset as f32)
        };
        self.handle
            .set_offset(point(px(0.), y.clamp(-self.handle.max_offset().y, px(0.))));
    }

    pub(super) fn prepare(
        &mut self,
        state: Option<&AgentState>,
        column: ReadingColumn,
        saved: Option<ReadingPlace>,
        bottom: bool,
        all: bool,
        window: &mut Window,
    ) {
        let height = window.viewport_size().height;
        let reflow = self.column != Some(column);
        let resized = reflow || height != self.height;
        let thread = state.filter(|s| !s.turns().is_empty()).and_then(AgentState::thread);
        let turns = state.map_or(&[][..], AgentState::turns);
        let first = turns.first().map_or(0, |t| t.turn);
        let changed = self.thread.as_deref() != thread;
        let use_list = turns.len() > FULL_THREAD_TURNS && !all;
        let rebuild = first != self.first || use_list != self.is_list();
        let restore = if changed {
            *self = Self {
                thread: thread.map(str::to_owned),
                ..Self::default()
            };
            thread.and(saved)
        } else if first < self.first && saved.is_some_and(|p| p.turn < self.first) {
            saved
        } else if !bottom && (rebuild || (resized && !use_list)) {
            self.position(false).map(|(_, mut place)| {
                if !reflow {
                    place.height = 0;
                }
                place
            })
        } else {
            None
        };
        let switching = !changed && !resized && first == self.first && use_list != self.is_list();
        self.fade_top = self.offset() < px(-1.);
        self.show_newest =
            thread.is_some() && !bottom && !self.near_bottom() && self.bounds().size.height >= px(NEWEST_HEIGHT);
        let from_row = self.full_position.take().filter(|_| switching);
        self.align = None;
        if !use_list {
            self.list = None;
        } else if self.list.is_none() || first != self.first {
            self.list = Some(ListState::new(turns.len(), ListAlignment::Bottom, px(320.)));
        } else if let Some(list) = &self.list {
            if reflow {
                list.remeasure();
            }
            let old = list.item_count();
            if old != turns.len() {
                let common = old.min(turns.len());
                list.splice(common..old, turns.len() - common);
            }
        }
        self.first = first;
        self.column = Some(column);
        self.height = height;
        #[cfg(test)]
        self.built.set(0);
        if let Some(place) = restore.filter(|p| !p.at_bottom && first <= p.turn) {
            if switching && !use_list {
                self.align = self
                    .turns
                    .borrow()
                    .iter()
                    .find(|(turn, _)| *turn == place.turn)
                    .map(|(turn, bounds)| {
                        Rc::new(Alignment {
                            turn: *turn,
                            top: AlignTop::Screen(bounds.top()),
                            layout: Cell::default(),
                        })
                    });
            } else if !use_list && place.message.is_none() && turns.iter().any(|t| t.turn == place.turn) {
                self.align = Some(Rc::new(Alignment {
                    turn: place.turn,
                    top: AlignTop::Saved(place),
                    layout: Cell::default(),
                }));
                window.on_next_frame(|window, _| window.refresh());
            } else if let (Some(list), Some(offset)) = (&self.list, from_row) {
                list.scroll_to(offset);
            } else {
                if let Some(list) = &self.list
                    && let Ok(item_ix) = turns.binary_search_by_key(&place.turn, |t| t.turn)
                {
                    list.scroll_to(ListOffset {
                        item_ix,
                        offset_in_item: px(0.),
                    });
                }
                let reading = self.clone();
                window.on_next_frame(move |window, _| {
                    reading.restore(place);
                    window.refresh();
                });
            }
        } else if bottom || restore.is_some() || (changed && thread.is_some()) {
            self.to_bottom();
        }
        self.turns.borrow_mut().clear();
        self.messages.borrow_mut().clear();
        self.matched.set(None);
    }
}

fn distance(place: ReadingPlace, bounds: Bounds<Pixels>) -> Pixels {
    if place.distance < 0 && place.height > 0 {
        bounds.size.height * (place.distance as f32 / place.height as f32)
    } else {
        px(place.distance as f32)
    }
}

enum AlignTop {
    Screen(Pixels),
    Saved(ReadingPlace),
}

struct Alignment {
    turn: u64,
    top: AlignTop,
    layout: Cell<Option<LayoutId>>,
}

struct Turn {
    row: AnyElement,
    number: u64,
    turns: Rc<RefCell<TurnBounds>>,
    target: Option<Rc<Alignment>>,
}

impl Element for Turn {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = self.row.request_layout(window, cx);
        if let Some(target) = &self.target {
            target.layout.set(Some(id));
        }
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.turns.borrow_mut().push((self.number, bounds));
        self.row.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.row.paint(window, cx);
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
