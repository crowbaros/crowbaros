// SPDX-License-Identifier: MIT
mod guidance;
mod menu;
mod position;
mod requests;
use crowbar_protocol::lever::{ForkMessage, ForkPoint, UpdateProject};
use gpui::{prelude::FluentBuilder as _, *};
pub(super) use menu::search::SearchHit;
pub(super) use requests::control_id as request_control;
pub(super) use requests::decision_control;
pub(super) use requests::visit;
use std::collections::{HashMap, HashSet};

use super::{
    AgentSurface,
    focus::activate_button,
    links::Link,
    rows::{self, Dimmed, HarnessMark, MenuEntry, MenuItem, Stand, ThreadRow},
    style, takes_presses, tracked,
    waits::{note_label, wait_title},
};
use crate::{
    agent::{self, AgentIntent, AgentRenderSnapshot, CopyWhat, ThreadAction, display_folder_path},
    theme::{Palette, literal_font},
    ui::{SendMessage, icon},
};

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) sidebar: ScrollHandle,
    sidebar_focus: Option<FocusHandle>,
    pub(super) focus_first: bool,
    pub(super) settings_return: Option<String>,
    chooser: Option<requests::Chooser>,
    machine: Option<requests::machine::Machine>,
    pub(super) thread_menu: Option<ThreadMenu>,
    search: Option<menu::search::Search>,
    return_focus: Option<menu::search::ReturnFocus>,
    before_visit: Option<position::DraftSelection>,
    sidebar_return: Option<position::SidebarFocus>,
    pressed_activity: Option<(requests::Kind, std::rc::Rc<[rows::ActivityTarget]>)>,
    activity_focus: [Option<FocusHandle>; requests::Kind::ALL.len()],
    activity_height: std::rc::Rc<std::cell::Cell<Pixels>>,
    activity_above: usize,
    activity_below: bool,
    observed_work: HashSet<String>,
    folder_focus: Option<(requests::Kind, FocusHandle)>,
    stop_all_focus: Option<FocusHandle>,
    expanded: HashSet<String>,
    details: HashSet<String>,
    pages: HashMap<String, usize>,
    list_revision: u64,
    pointer: Option<String>,
    save_pending: bool,
    dirty: bool,
    search_folded: HashSet<String>,
    query: String,
    restore_focus: Option<String>,
    page_end: Option<String>,
    restore_offset: Option<i32>,
    last_focus: Option<String>,
    rows: Vec<ListControl>,
    pub(super) in_thread_area: bool,
    pub(super) list_shown: bool,
}

struct ListControl {
    id: String,
    focus: FocusHandle,
    project: Option<String>,
    heading: bool,
}

struct Controls {
    narrow: bool,
    focused: Option<String>,
    previous: HashMap<String, FocusHandle>,
    visible: Vec<ListControl>,
}

impl Controls {
    fn push(&mut self, id: &str, project: Option<&str>, heading: bool, cx: &mut Context<AgentSurface>) -> FocusHandle {
        self.push_if(id, project, heading, true, cx)
    }

    fn push_if(
        &mut self,
        id: &str,
        project: Option<&str>,
        heading: bool,
        enabled: bool,
        cx: &mut Context<AgentSurface>,
    ) -> FocusHandle {
        let mut focus = self.previous.remove(id).unwrap_or_else(|| cx.focus_handle());
        if focus.tab_stop != enabled {
            focus = focus.tab_stop(enabled);
        }
        self.visible.push(ListControl {
            id: id.into(),
            focus: focus.clone(),
            project: project.map(str::to_owned),
            heading,
        });
        focus
    }
}

/// The menu's width, and the width of the menu Copy opens.
const MENU_WIDTH: f32 = 216.;
const COPY_WIDTH: f32 = 168.;
const MENU_ITEM: f32 = 30.;
/// The height of a thread's row, and of the line of its title.
const ROW: f32 = 30.;
const ROW_LINE: f32 = 20.;
const MENU_PAD: f32 = 6.;
/// A rule between two groups of items, with the room around it.
const MENU_GROUP_GAP: f32 = 8.;
/// The room kept between a menu and the surface's edge.
const MENU_EDGE: f32 = 8.;

/// The menu's width, the width of the menu Copy opens and the height of an
/// item, beside the person's text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MenuMeasure {
    pub(crate) width: f32,
    pub(crate) copy_width: f32,
    pub(crate) item: f32,
}

impl MenuMeasure {
    pub(crate) fn new(p: Palette) -> Self {
        Self {
            width: p.grow(MENU_WIDTH).into(),
            copy_width: p.grow(COPY_WIDTH).into(),
            item: p.grow(MENU_ITEM).into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum RowKind {
    Thread,
    Draft,
    Project { source: String },
    Link { link: Link, back: Option<FocusHandle> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Rename {
    Thread(String),
    Project { id: String, source: String },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThreadMenu {
    id: String,
    kind: RowKind,
    removing_project: bool,
    reply: Option<u64>,
    message: Option<ForkPoint>,
    query: Option<String>,
    from_row: bool,
    /// Where the pointer was, or the row is, from the surface's corner.
    pub(crate) at: Point<Pixels>,
    /// The item the keys are on, counted through the menu's groups.
    pub(crate) row: Option<usize>,
    /// The menu of what to copy is open.
    pub(crate) copy_open: bool,
    /// That menu has room beside this one, and opens as the pointer comes
    /// to Copy. Without room it covers this menu's last items, and opens
    /// only on a press or a key.
    pub(crate) copy_beside: bool,
    /// The item of that menu the keys are on.
    pub(crate) copy_row: Option<usize>,
}

impl ThreadMenu {
    /// The control of the row the menu belongs to.
    fn source(&self) -> String {
        match &self.kind {
            RowKind::Thread => format!("thread:{}", self.id),
            RowKind::Draft | RowKind::Link { .. } => self.id.clone(),
            RowKind::Project { source } => source.clone(),
        }
    }

    fn groups(
        &self,
        row: &agent::types::ThreadSummary,
        agent: &agent::AgentController,
        connected: bool,
    ) -> Vec<Vec<MenuEntry>> {
        let state = agent.state();
        if let Some(point) = self.message {
            let is_reply = point.message == ForkMessage::Reply;
            let has_text =
                state
                    .turns()
                    .iter()
                    .find(|t| t.turn == point.turn)
                    .is_some_and(|turn| match point.message {
                        ForkMessage::Message => !turn.message.trim().is_empty(),
                        ForkMessage::Steer(index) => turn
                            .steered
                            .get(index as usize)
                            .is_some_and(|s| !s.text.trim().is_empty()),
                        ForkMessage::Reply => false,
                    });
            let can_copy = has_text
                && (connected
                    || point.message != ForkMessage::Message
                    || state
                        .turns()
                        .iter()
                        .find(|t| t.turn == point.turn)
                        .is_none_or(|t| t.cut_message.is_none()));
            let can_link = crowbar_protocol::lever::message_link(&row.thread, point).is_some();
            let note = agent::controller::notes_project(state, agent.project()).map(|_| {
                let written = is_reply
                    && state
                        .turns()
                        .iter()
                        .any(|turn| turn.turn == point.turn && !turn.answer.trim().is_empty());
                agent.can_open_project_panel() && (has_text || written)
            });
            return rows::message_menu(rows::MessageItems {
                enabled: connected,
                edit: has_text,
                copy: can_copy,
                link: can_link,
                is_reply,
                goal: (point.message == ForkMessage::Message
                    && row.conversation
                    && agent::controller::goal_conversation(state, agent.project())
                        .is_some_and(|(_, thread)| thread == row.thread)
                    && agent::controller::goal_message(state, point.turn).is_some())
                .then(|| agent.can_open_project_panel()),
                note,
            });
        }
        let mut thread = row.clone();
        thread.last_reply = self.reply;
        if let Some(query) = &self.query {
            rows::commands(&thread, connected, query)
        } else {
            rows::thread_menu(&thread, connected)
        }
    }
}

/// The next item a key moves to from `from`, skipping what cannot be taken.
/// It stops at the ends.
pub(crate) fn step_row(entries: &[MenuEntry], from: Option<usize>, down: bool) -> Option<usize> {
    let enabled = |ix: &usize| entries.get(*ix).is_some_and(|entry| entry.enabled);
    match (from, down) {
        (None, true) => (0..entries.len()).find(enabled),
        (None, false) => (0..entries.len()).rev().find(enabled),
        (Some(at), true) => (at + 1..entries.len()).find(enabled).or(Some(at)),
        (Some(at), false) => (0..at).rev().find(enabled).or(Some(at)),
    }
}

/// How tall the menu is, for `groups` of items.
fn menu_height(groups: &[Vec<MenuEntry>], measure: MenuMeasure) -> f32 {
    let items: usize = groups.iter().map(Vec::len).sum();
    2. * MENU_PAD + items as f32 * measure.item + groups.len().saturating_sub(1) as f32 * MENU_GROUP_GAP
}

/// Where a menu of `size` goes so that it opens at `at` and stays inside a
/// surface of `within`.
pub(crate) fn place_menu(at: (f32, f32), size: (f32, f32), within: (f32, f32)) -> (f32, f32) {
    let fit = |at: f32, size: f32, within: f32| at.min(within - size - MENU_EDGE).max(MENU_EDGE);
    (fit(at.0, size.0, within.0), fit(at.1, size.1, within.1))
}

/// Where the menu Copy opens goes: to the right of the menu where there is
/// room, to its left where there is that, and over it, under Copy, in a
/// surface too narrow for either.
pub(crate) fn place_copy_menu(
    menu: (f32, f32),
    copy_row_top: f32,
    copies: usize,
    within: (f32, f32),
    measure: MenuMeasure,
) -> (f32, f32) {
    let size = (measure.copy_width, 2. * MENU_PAD + copies as f32 * measure.item);
    match copy_menu_beside(menu.0, within.0, measure) {
        Some(x) => place_menu((x, copy_row_top - MENU_PAD), size, within),
        None => place_menu((menu.0 + 24., copy_row_top + measure.item), size, within),
    }
}

/// Where the menu Copy opens starts when it has room beside the menu, to
/// its right or else its left. With none, it opens over the menu's own
/// items, and so only when the person asks for it.
pub(crate) fn copy_menu_beside(menu_left: f32, within: f32, measure: MenuMeasure) -> Option<f32> {
    let width = measure.copy_width;
    let right = menu_left + measure.width - 4.;
    let left = menu_left - width + 4.;
    if right + width + MENU_EDGE <= within {
        Some(right)
    } else if left >= MENU_EDGE {
        Some(left)
    } else {
        None
    }
}

/// Whether the menu Copy opens is open after a press on Copy. Beside the
/// menu it is open already, as the pointer came to Copy, and a press keeps
/// it. Over the menu, a second press puts it away to show what it covers.
pub(crate) fn copy_open_after_press(beside: bool, open: bool) -> bool {
    beside || !open
}

pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the person changed the title in the field it is named in.
pub(crate) fn title_was_typed(opened_with: &str, now: &str) -> bool {
    one_line(opened_with) != one_line(now)
}

fn monogram_colors(mark: &HarnessMark, ground: u32, p: Palette) -> (u32, u32) {
    let tile = mark.accent.unwrap_or_else(|| style::mix(p.surface, p.muted, 0.5));
    let (tile, ink) = if mark.dimmed.is_some() {
        (style::mix(ground, tile, 0.48), p.muted)
    } else {
        (tile, crowbar_theme::contrast_fg(tile))
    };
    (tile, crowbar_theme::ensure_contrast(ink, tile, 4.5))
}

/// A harness's icon, `size` high: its kind's mark in the mark's own colour,
/// with the instance's accent at its corner where the person has two of the
/// kind; or, for a harness with no mark, its letters on the accent. Dimmed
/// when the instance is off or removed. `ground` is what it is drawn on,
/// which rings the accent so it reads over the mark.
pub(crate) fn harness_icon(mark: &HarnessMark, size: f32, ground: u32, p: Palette) -> Div {
    let Some(art) = mark.art() else {
        let (tile, ink) = monogram_colors(mark, ground, p);
        return div()
            .flex_none()
            .h(px(size))
            .min_w(px(size + 2.))
            .px(px(3.))
            .rounded(px(5.))
            .bg(rgb(tile))
            .text_color(rgb(ink))
            .font(literal_font(p.mono))
            .text_size(px((size * 0.60).clamp(9., 11.)))
            .font_weight(FontWeight::BOLD)
            .flex()
            .items_center()
            .justify_center()
            .child(mark.letters.clone());
    };
    art.icon(size, p.is_dark(), mark.badge(), ground)
        .when(mark.dimmed.is_some(), |icon| icon.opacity(0.38))
}

pub(super) fn inline_harness_icon(mark: &HarnessMark, ground: u32, p: Palette) -> Div {
    match mark.art() {
        Some(mut art) if art.fill(p.is_dark()).is_some() && mark.dimmed.is_none() => {
            art.colour = crowbar_ui::harness_marks::MarkColour::Fill {
                light: p.muted,
                dark: p.muted,
            };
            art.icon(14., p.is_dark(), mark.badge(), ground)
        }
        _ => harness_icon(mark, 14., ground, p),
    }
}

/// What the pointer is told of a harness's icon.
fn harness_tip(mark: &HarnessMark) -> String {
    match mark.dimmed {
        None => mark.name.clone(),
        Some(Dimmed::Off) => format!("{} is off", mark.name),
        Some(Dimmed::Removed) => format!("{} was removed", mark.name),
    }
}

struct RowPlace<'a> {
    id: &'a str,
    hint: Option<&'a rows::TitleHint>,
    project: Option<&'a str>,
    draft: bool,
    current: bool,
    enabled: bool,
    folder: Option<&'a str>,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    state: &'a agent::AgentState,
}

fn stand_color(stand: &Stand, p: Palette) -> u32 {
    match stand {
        Stand::Waiting | Stand::Held => p.warning(),
        Stand::Working => p.focus,
        Stand::Queued => p.text,
        Stand::Failed | Stand::Interrupted => p.danger(),
        Stand::Done => p.success(),
        Stand::Unread => p.text,
        Stand::Draft | Stand::Finished | Stand::Stopping | Stand::Stopped | Stand::Ago(_) => p.muted,
    }
}

fn row_number(place: &RowPlace<'_>, p: Palette) -> Option<Stateful<Div>> {
    place.hint.map(|hint| {
        let key = format!("thread-hint-{}", place.id);
        let number = format!("#{}", hint.number);
        div()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || key.clone())
            .role(Role::Label)
            .aria_label(number.clone())
            .flex_none()
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .line_height(p.interface.line(20.))
            .child(number)
    })
}

fn row_label(row: &ThreadRow, place: &RowPlace<'_>, expanded: bool, number: Option<Stateful<Div>>, p: Palette) -> Div {
    let key = format!("thread-title-{}", place.id);
    let name = div()
        .debug_selector(move || key.clone())
        .min_w_0()
        .text_size(p.interface.px(style::UI))
        .font_weight(if expanded || place.current || row.unread {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(rgb(if row.titling { p.muted } else { p.text }));
    let status = div()
        .flex_none()
        .text_size(p.interface.px(style::SMALL))
        .text_color(rgb(stand_color(&row.stand, p)));
    let body = div().flex_1().min_w_0().flex();
    if !expanded {
        let label = match row.stand {
            Stand::Waiting => "Waiting",
            Stand::Done => "Unread",
            _ => row.stand.label(),
        };
        let title = SharedString::from(row.title.clone());
        let name = if place.hint.is_some() {
            name.child(title)
        } else {
            name.child(style::clipped_text(title.clone(), title, p))
        };
        return body
            .items_center()
            .gap(px(6.))
            .child(name.text_ellipsis())
            .children(number)
            .child(status.ml_auto().child(label.to_owned()));
    }
    let label = match &row.stand {
        Stand::Done | Stand::Finished | Stand::Stopped | Stand::Interrupted if row.unread => {
            format!("{}, unread", row.stand.label())
        }
        Stand::Ago(when) if when == "now" => "Updated just now".to_owned(),
        Stand::Ago(when) => format!("Updated {when} ago"),
        stand => stand.label().to_owned(),
    };
    body.flex_col()
        .line_height(p.interface.line(20.))
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(6.))
                .child(
                    name.whitespace_normal()
                        .id(SharedString::from(format!("thread-title-{}", place.id)))
                        .role(Role::Label)
                        .aria_label(row.title.clone())
                        .child(row.title.clone()),
                )
                .children(number),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap_x(px(6.))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(
                    status
                        .id(SharedString::from(format!("thread-status-{}", place.id)))
                        .role(Role::Label)
                        .aria_label(label.clone())
                        .child(label),
                )
                .when_some(row.notes.as_ref(), |d, note| {
                    d.child(
                        div()
                            .min_w_0()
                            .id(SharedString::from(format!("thread-notes-{}", place.id)))
                            .role(Role::Label)
                            .aria_label(note.clone())
                            .child(format!("·\u{a0}\u{a0}{note}")),
                    )
                }),
        )
        .when_some(place.hint, |d, hint| {
            d.child(
                div()
                    .w_full()
                    .id(SharedString::from(format!("thread-start-{}", place.id)))
                    .role(Role::Label)
                    .aria_label(hint.detail.clone())
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .whitespace_normal()
                    .child(hint.detail.clone()),
            )
        })
}

impl AgentSurface {
    pub(crate) fn toggle_details(&mut self, id: &str, expanded: bool, cx: &mut Context<Self>) {
        self.navigation_mut().dirty = true;
        if expanded {
            self.navigation_mut().details.insert(id.to_owned());
        } else {
            self.navigation_mut().details.remove(id);
            self.model.update(cx, |model, _| model.agent.hide_guidance(id));
        }
        cx.notify();
    }

    fn compact_row(
        &self,
        row: ThreadRow,
        place: RowPlace<'_>,
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let RowPlace {
            id,
            project,
            draft,
            current,
            enabled,
            ..
        } = place;
        let in_thread_area = self.navigation().in_thread_area;
        let renaming = !draft && matches!(&self.renaming, Some(Rename::Thread(key)) if key == id);
        let kind = if draft { RowKind::Draft } else { RowKind::Thread };
        let menu_open = self
            .navigation()
            .thread_menu
            .as_ref()
            .is_some_and(|menu| menu.id == id && menu.kind == kind);
        let control = if draft { id.to_owned() } else { format!("thread:{id}") };
        let open = if draft {
            ThreadAction::OpenDraft(id.to_owned())
        } else {
            ThreadAction::Open(id.to_owned())
        };
        let menu_id = id.to_owned();
        let key_id = id.to_owned();
        let fill = style::hover_fill(p);
        let expanded = !renaming && self.navigation().details.contains(id);
        let mut title = row.title.clone();
        let mut name = row.name();
        if let Some(hint) = place.hint {
            title = format!("{title} #{}, {}", hint.number, hint.detail);
            name = format!("{name}, thread #{}, {}", hint.number, hint.detail);
        }
        let tip_title = title.clone();
        let number = row_number(&place, p).filter(|_| !renaming);
        let (leading, trailing) = if controls.narrow {
            (number, None)
        } else {
            (None, number)
        };
        let row_height = p.grow(ROW);
        let line_height = p.interface.line(ROW_LINE);
        let primary = div()
            .id(SharedString::from(format!("thread-{id}")))
            .role(Role::ListItem)
            .aria_label(name)
            .aria_description(match (current, expanded) {
                (true, true) => "Current thread. Left arrow to close details.",
                (true, false) => "Current thread. Right arrow for details.",
                (false, true) => "Left arrow to close details.",
                (false, false) => "Right arrow for details.",
            })
            .aria_disabled(!enabled)
            .track_focus(&controls.push_if(&control, project, false, enabled && !renaming, cx))
            .tab_index(0)
            .relative()
            .flex_1()
            .min_w_0()
            .when(!expanded, |r| r.h(row_height).items_center())
            .when(expanded, |r| {
                r.min_h(row_height)
                    .py(px(4.))
                    .pt((row_height - line_height) / 2. - px(1.))
                    .items_start()
            })
            .pl(px(if leading.is_some() { 0. } else { 28. }))
            .pr(px(3.))
            .border_1()
            .border_color(transparent_black())
            .rounded(px(style::RADIUS_S))
            .focus(style::button_focus(p))
            .when(enabled && !renaming, |r| {
                r.cursor_pointer().hover(move |s| s.bg(rgb(fill)))
            })
            .when(!enabled, |r| r.opacity(0.55))
            .flex()
            .gap(px(6.))
            .when(current, |r| {
                r.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(rgb(p.focus)),
                )
            })
            .when(renaming, |r| {
                r.child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(p.grow(24.))
                        .px(px(4.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.focus))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.rename_input.clone())
                        .child(tracked(&self.frame, "thread-rename".into(), in_thread_area)),
                )
            })
            .children(leading.map(|n| n.min_w(p.grow(22.)).text_right()))
            .when(!renaming, |r| {
                r.child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .when(expanded, |d| d.mt((line_height - px(6.)) / 2.))
                        .map(|slot| match row.stand {
                            Stand::Draft | Stand::Finished | Stand::Ago(_) if !row.unread => slot,
                            Stand::Stopped | Stand::Interrupted if !row.unread => slot,
                            Stand::Queued => slot.rounded_full().border_1().border_color(rgb(p.muted)),
                            _ => slot.child(style::state_dot(stand_color(&row.stand, p))),
                        }),
                )
                .child(row_label(&row, &place, expanded, trailing, p))
            })
            .when(!expanded && !renaming && place.hint.is_some(), |r| {
                r.tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip_title.clone(), p)).into())
            })
            .child(tracked(&self.frame, control, in_thread_area))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if draft {
                        this.open_draft_menu(menu_id.clone(), event.position, w, cx);
                    } else {
                        this.open_thread_menu(menu_id.clone(), event.position, w, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                if this.renaming.is_some() || this.navigation().thread_menu.is_some() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                if key == "f2" && !draft {
                    cx.stop_propagation();
                    this.start_rename(key_id.clone(), w, cx);
                } else if key == "menu" || (key == "f10" && event.keystroke.modifiers.shift) {
                    cx.stop_propagation();
                    let at = this.row_corner(&key_id);
                    if draft {
                        this.open_draft_menu(key_id.clone(), at, w, cx);
                    } else {
                        this.open_thread_menu(key_id.clone(), at, w, cx);
                    }
                } else if matches!(key, "right" | "left") && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.toggle_details(&key_id, key == "right", cx);
                }
            }))
            .when(enabled && !renaming, |button| {
                activate_button(
                    button,
                    move |this, w, cx| {
                        if this.renaming.is_none() {
                            this.action(open.clone(), w, cx);
                        }
                    },
                    cx,
                )
            });
        let mut line = div()
            .w_full()
            .flex_none()
            .flex()
            .when(!expanded, Styled::items_center)
            .when(expanded, Styled::items_start)
            .rounded(px(style::RADIUS_S))
            .when(current || menu_open, |line| line.bg(rgb(fill)))
            .child(primary);
        let keep_stop = controls.focused.as_deref().and_then(|s| s.strip_prefix("stop-thread:")) == Some(id);
        if !renaming && !draft && (row.stand.active() || keep_stop) {
            let stop = format!("stop-thread:{id}");
            let enabled = row.stand.active() && place.state.connected();
            let tip = format!("Stop {title}");
            let intent = AgentIntent::StopListed(id.to_owned());
            line = line.child(
                div()
                    .id(SharedString::from(stop.clone()))
                    .role(Role::Button)
                    .aria_label(tip.clone())
                    .aria_disabled(!enabled)
                    .track_focus(&controls.push_if(&stop, project, false, enabled, cx))
                    .relative()
                    .tab_index(0)
                    .flex_none()
                    .size(px(26.))
                    .when(expanded, |s| s.mt((row_height - px(26.)) / 2.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(enabled, |s| {
                        s.cursor_pointer()
                            .bg(rgb(style::mix(p.canvas, p.danger(), 0.10)))
                            .hover(move |s| s.bg(rgb(style::mix(p.canvas, p.danger(), 0.20))))
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    })
                    .child(
                        div()
                            .size(px(9.))
                            .rounded(px(2.))
                            .bg(rgb(if enabled { p.danger() } else { p.muted })),
                    )
                    .child(tracked(&self.frame, stop, in_thread_area))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .when(enabled, |button| {
                        activate_button(
                            button,
                            move |this, w, cx| {
                                this.dispatch_intent(intent.clone(), w, cx);
                            },
                            cx,
                        )
                    }),
            );
        } else if !renaming {
            line = line.child(div().flex_none().w(px(26.)));
        }
        if !renaming {
            let detail = format!("thread-details:{id}");
            let key_id = id.to_owned();
            let label = SharedString::from(format!("Details for {title}"));
            let button_id = SharedString::from(detail.clone());
            let glyph = if expanded {
                crowbar_ui::Icon::ChevronUp
            } else {
                crowbar_ui::Icon::ChevronDown
            };
            line = line.child(
                style::icon_control(button_id, label.clone(), true, p)
                    .ml(px(8.))
                    .when(expanded, |button| button.mt((row_height - px(style::CONTROL)) / 2.))
                    .when(expanded, |button| button.bg(rgb(fill)))
                    .when(!expanded, |button| {
                        button.tooltip(move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into())
                    })
                    .aria_expanded(expanded)
                    .child(p.icon(glyph, if expanded { p.text } else { p.muted }, 16.))
                    .track_focus(&controls.push(&detail, project, false, cx))
                    .child(tracked(&self.frame, detail, in_thread_area))
                    .map(|button| {
                        activate_button(
                            button,
                            move |this, _, cx| this.toggle_details(&key_id, !expanded, cx),
                            cx,
                        )
                    }),
            );
        }
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(line)
            .when(expanded, |r| r.child(self.row_details(&row, &place, controls, p, cx)))
    }

    fn row_details(
        &self,
        row: &ThreadRow,
        place: &RowPlace<'_>,
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let icon_space = if controls.narrow { 22. } else { 26. };
        let field = |key: &'static str, value: String, label: String| {
            div()
                .w_full()
                .flex()
                .items_start()
                .child(
                    div()
                        .debug_selector(move || format!("detail-label-{key}"))
                        .flex_none()
                        .w(p.interface.px(style::SMALL) * 4.5)
                        .child(key),
                )
                .child(
                    div()
                        .w(px(icon_space))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .pr(px(4.))
                        .when(key == "Harness", |d| {
                            d.child(
                                inline_harness_icon(&row.harness, p.canvas, p)
                                    .debug_selector(|| "detail-harness-icon".into())
                                    .mt((p.interface.line(18.) - px(14.)) / 2.),
                            )
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("detail-{}-{key}", place.id)))
                        .role(Role::Label)
                        .aria_label(label)
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(p.text))
                        .whitespace_normal()
                        .when(matches!(key, "Model ID" | "Folder"), |d| {
                            d.font(literal_font(p.mono))
                                .text_size(p.mono.px(style::SMALL))
                                .line_height(p.mono.line(18.))
                        })
                        .child(
                            div()
                                .debug_selector(move || format!("detail-value-{key}"))
                                .min_w_0()
                                .child(value),
                        ),
                )
        };
        let harness = harness_tip(&row.harness);
        let mut detail = div()
            .w_full()
            .pl(px(41.))
            .pr(px(8.))
            .pt(px(4.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_color(rgb(p.muted))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .child(field("Harness", harness.clone(), harness))
            .when_some(row.model.as_deref(), |d, model| {
                d.child(field("Model", model.to_owned(), format!("Model {model}")))
                    .when_some(
                        place.model.filter(|id| *id != model && !id.trim().is_empty()),
                        |d, id| d.child(field("Model ID", id.to_owned(), id.to_owned())),
                    )
            })
            .when_some(place.effort, |d, effort| {
                d.child(field(
                    "Effort",
                    place.state.effort_label(None, effort),
                    format!("Effort {effort}"),
                ))
            })
            .when_some(place.folder, |d, folder| {
                d.child(field("Folder", folder.to_owned(), folder.to_owned()))
            })
            .children(row.child_notes.iter().enumerate().map(|(index, (stand, line))| {
                div()
                    .id(SharedString::from(format!("detail-{}-{index}", place.id)))
                    .role(Role::Label)
                    .aria_label(line.clone())
                    .text_color(rgb(stand_color(stand, p)))
                    .w_full()
                    .whitespace_normal()
                    .child(line.clone())
            }));
        if !place.draft {
            for wait in place.state.waits_of(place.id) {
                let today = chrono::Local::now().date_naive();
                let format = crowbar_ui::time_format::current(cx);
                let title = wait_title(wait, today, format);
                detail = detail.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .id(SharedString::from(format!("detail-wait-{}", wait.wait)))
                                .role(Role::Label)
                                .aria_label(title.clone())
                                .text_color(rgb(p.text))
                                .w_full()
                                .whitespace_normal()
                                .child(title),
                        )
                        .children(note_label(wait, "detail", today, format)),
                );
            }
            let attachments = rows::Attachments::of(place.state.threads());
            for child in place
                .state
                .threads()
                .iter()
                .filter(|child| !child.archived && attachments.is_under(child, place.id))
            {
                let control = format!("attached:{}", child.thread);
                let action = ThreadAction::Open(child.thread.clone());
                let enter = action.clone();
                let mut name = rows::attached_title(&attachments, place.id, child);
                if child.side.is_some() {
                    name = format!("Side · {name}");
                }
                let enabled = place.enabled;
                detail = detail.child(
                    div()
                        .id(SharedString::from(control.clone()))
                        .role(Role::Button)
                        .aria_label(format!("Open attached thread {name}"))
                        .aria_disabled(!enabled)
                        .track_focus(&controls.push_if(&control, place.project, false, enabled, cx))
                        .relative()
                        .tab_index(0)
                        .py(px(4.))
                        .px(px(4.))
                        .w_full()
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .focus(style::button_focus(p))
                        .when(enabled, |b| {
                            b.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                        })
                        .when(!enabled, |b| b.opacity(0.55))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icon("chevron-right", p.muted, 12.).flex_none())
                        .child(div().min_w_0().flex_1().child(name))
                        .child(tracked(&self.frame, control, self.navigation().in_thread_area))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if enabled {
                                this.action(action.clone(), w, cx);
                            }
                        }))
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            if enabled {
                                this.action(enter.clone(), w, cx);
                            }
                        })),
                );
            }
            detail = detail.children(self.thread_guidance(place, controls, p, cx));
        }
        detail
    }

    fn expand_project(&mut self, id: &str, expanded: bool, cx: &mut Context<Self>) {
        let nav = self.navigation_mut();
        nav.dirty = true;
        let (changes, add) = if nav.query.is_empty() {
            (&mut nav.expanded, expanded != id.is_empty())
        } else {
            (&mut nav.search_folded, !expanded)
        };
        if add {
            changes.insert(id.to_string());
        } else {
            changes.remove(id);
        }
        cx.notify();
    }

    pub(super) fn move_to_tab_stop(&self, step: fn(&mut Window, &mut App), w: &mut Window, cx: &mut App) {
        step(w, cx);
        let list = self.navigation();
        if list.list_shown
            && let Some(index) = list.focused(w)
        {
            list.reveal_through(&self.frame, &list.rows[index], None, w, cx);
        }
    }

    pub(crate) fn thread_menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.navigation().search_open() {
            self.search_key(key, window, cx)
        } else {
            self.row_menu_key(key, window, cx)
        }
    }

    pub(super) fn thread_menu_layer(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        if self.navigation().search_open() {
            let activity = self.search_activity(p, window, cx);
            self.search_layer(activity, p, window, cx)
        } else {
            self.row_menu_layer(controller, p, window, cx)
        }
    }

    pub(super) fn focus_list_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.navigation().search_open() {
            return;
        }
        if std::mem::take(&mut self.navigation_mut().dirty) {
            self.save_position(window, cx);
        }
        if self.navigation().rows.is_empty()
            && !self.navigation().focus_first
            && self.navigation().restore_focus.as_deref() != Some("filter")
        {
            return;
        }
        if let Some(id) = &self.navigation().restore_focus
            && id != "filter"
            && !self.navigation().focus_first
            && !self.navigation().rows.iter().any(|r| r.id == *id)
            && self.model.read(cx).agent.state().list_revision() == 0
        {
            return;
        }
        if let Some(offset) = self.navigation_mut().restore_offset.take() {
            self.list_scroll().set_offset(point(px(0.), px(offset as f32)));
        }
        let page_end = self.navigation_mut().page_end.take();
        if std::mem::take(&mut self.navigation_mut().focus_first) {
            self.navigation_mut().restore_focus = None;
            self.list_scroll().set_offset(Point::default());
            if let Some(first) = self.navigation().rows.iter().find(|r| r.focus.tab_stop) {
                window.focus(&first.focus, cx);
            } else {
                window.focus(&self.filter_input.focus_handle(cx), cx);
            }
        } else if let Some(id) = self.navigation_mut().restore_focus.take() {
            if id == "filter" {
                window.focus(&self.filter_input.focus_handle(cx), cx);
            } else if let Some(item) = self.navigation().rows.iter().find(|r| r.id == id && r.focus.tab_stop) {
                window.focus(&item.focus, cx);
                self.navigation()
                    .reveal_through(&self.frame, item, page_end, window, cx);
            }
        }
        let focus = self
            .navigation()
            .focused(window)
            .map(|i| self.navigation().rows[i].id.clone());
        if focus != self.navigation().last_focus {
            self.navigation_mut().last_focus = focus;
            self.save_position(window, cx);
        }
    }

    pub(super) fn close_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.navigation().sidebar_focused(window, cx)
            && let Some(previous) = window.focused(cx)
        {
            cx.defer_in(window, move |this, w, cx| {
                if previous.is_focused(w) && !this.navigation().list_shown {
                    if this.editing_thread_list(w, cx) {
                        this.action(ThreadAction::List, w, cx);
                    } else {
                        this.return_to_thread(w, cx);
                    }
                }
            });
        }
    }

    pub(super) fn list_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        let focused = self.navigation().focused(w);
        if key == "left" && modifiers.alt && !modifiers.control && !modifiers.shift && !modifiers.platform {
            if event.is_held {
                return true;
            }
            let snapshot = self.model.read(cx).agent.render_snapshot();
            if snapshot.back_from_visit {
                self.action(ThreadAction::BackFromVisit, w, cx);
            } else if snapshot.back_from_list {
                self.action(ThreadAction::BackFromList, w, cx);
            } else if !snapshot.state.list_view() && self.navigation().sidebar_focused(w, cx) {
                self.return_to_thread(w, cx);
            } else {
                return false;
            }
            return true;
        }
        if modifiers.control && modifiers.shift && !modifiers.alt && !modifiers.platform && key == "a" {
            if !event.is_held {
                self.show_machine_activity(w, cx);
            }
            return true;
        }
        if modifiers.control && !modifiers.alt && !modifiers.platform && matches!(key, "l" | "n") {
            if event.is_held {
                return true;
            }
            if key == "l" && modifiers.shift {
                let agent = &self.model.read(cx).agent;
                let activity = rows::Activity::for_mark(agent);
                self.show_requests(&activity.waiting, w, cx);
                return true;
            }
            let action = if key == "l" {
                self.navigation_mut().focus_first = true;
                if !self.navigation().in_thread_area
                    && self.navigation().list_shown
                    && style::layout_for(w.viewport_size().width.into()) == style::Layout::Split
                {
                    self.put_away_header_menus(w, cx);
                    self.focus_list_start(w, cx);
                    return true;
                }
                ThreadAction::List
            } else if modifiers.shift {
                let project = if let Some(index) = focused {
                    self.navigation().rows[index].project.clone()
                } else {
                    let agent = &self.model.read(cx).agent;
                    agent
                        .selected_project()
                        .filter(|id| agent.project().get(id).is_some())
                        .map(str::to_owned)
                };
                project.map_or(
                    ThreadAction::FindDestination { new_thread: true },
                    ThreadAction::NewInProject,
                )
            } else {
                self.model.read(cx).agent.new_thread_action()
            };
            self.action(action, w, cx);
            return true;
        }
        let Some(index) = focused else { return false };
        let row = &self.navigation().rows[index];
        if row.heading
            && let Some(id) = row.project.clone()
        {
            let source = row.id.clone();
            if key == "f2" && !modifiers.modified() {
                self.start_project_rename(id, source, w, cx);
                return true;
            }
            if (key == "menu" || key == "f10" && modifiers.shift)
                && !modifiers.control
                && !modifiers.alt
                && !modifiers.platform
            {
                let at = self.row_corner(&source);
                self.open_row_menu(id, RowKind::Project { source }, at, w, cx);
                return true;
            }
        }
        if modifiers.modified() {
            return false;
        }
        match key {
            "up" | "down" | "home" | "end" => {
                let rows = &self.navigation().rows;
                let vertical = |r: &&ListControl| {
                    r.focus.tab_stop
                        && !r.id.starts_with("project-options:")
                        && !r.id.starts_with("project-disclosure:")
                };
                let next = match key {
                    "up" => rows[..index].iter().rev().find(vertical),
                    "home" => rows.iter().find(vertical),
                    "end" => rows.iter().rev().find(vertical),
                    _ => rows[index + 1..].iter().find(vertical),
                };
                if let Some(next) = next {
                    self.navigation().focus_row(&self.frame, next, w, cx);
                }
                self.navigation_mut().settings_return = None;
            }
            "left" | "right" if row.heading => {
                let id = row.project.clone();
                if let Some(first) = self.navigation().rows.iter().find(|r| r.heading && r.project == id) {
                    self.navigation().focus_row(&self.frame, first, w, cx);
                }
                self.expand_project(id.as_deref().unwrap_or_default(), key == "right", cx);
            }
            _ => return false,
        }
        true
    }

    fn project_heading(
        &self,
        group: &rows::Group<'_>,
        controller: &AgentRenderSnapshot,
        controls: &mut Controls,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let in_thread_area = self.navigation().in_thread_area;
        let key = group.key();
        let expanded = self.navigation().expanded(key);
        let ready = controller.state.may_leave() && !controller.project.saving;
        let name = group.name(&controller.project.saved);
        let heading = format!("project-heading:{}", group.id.unwrap_or("none"));
        let toggle = key.to_owned();
        let description = group
            .project
            .map_or_else(|| name.clone(), |project| project.primary.clone());
        let pinned = group.project.is_some_and(|project| project.pinned);
        let description = if pinned {
            format!("Pinned, {description}")
        } else {
            description
        };
        let conversation = group.project.map(|project| project.id.clone());
        let description = if conversation.is_some() {
            format!("Open project conversation · {description}")
        } else {
            description
        };
        let tip = format!("{name} · {description}");
        let context_source = heading.clone();
        let renaming = matches!(&self.renaming, Some(Rename::Project { id, .. }) if id == key);
        let title = div()
            .id(SharedString::from(heading.clone()))
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_description(description)
            .when_some(group.project, |title, project| {
                let id = project.id.clone();
                title.aria_keyshortcuts("F2 Shift+F10").on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.open_row_menu(
                            id.clone(),
                            RowKind::Project {
                                source: context_source.clone(),
                            },
                            event.position,
                            w,
                            cx,
                        );
                    }),
                )
            })
            .when(conversation.is_none(), |b| b.aria_expanded(expanded))
            .aria_disabled(conversation.is_some() && !ready)
            .track_focus(&controls.push(&heading, group.id, true, cx))
            .tab_index(0)
            .relative()
            .min_w_0()
            .flex_1()
            .h(p.grow(style::CONTROL))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .when(conversation.is_none(), |b| {
                b.child(icon(if expanded { "chevron-down" } else { "chevron-right" }, p.muted, 12.).flex_none())
            })
            .child(
                p.icon(
                    group.project.map_or(crowbar_ui::Icon::Folder, |project| {
                        crate::catalog::project_icon(&project.icon)
                    }),
                    if group.project.is_some() { p.text } else { p.muted },
                    15.,
                )
                .flex_none(),
            )
            .when(pinned, |r| {
                r.child(p.icon(crowbar_ui::Icon::Pin, p.text, 13.).flex_none())
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_size(p.interface.px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child(name.clone()),
            )
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
            .child(tracked(&self.frame, heading, in_thread_area))
            .map(|button| {
                activate_button(
                    button,
                    move |this, w, cx| match &conversation {
                        Some(id) if ready => this.action(ThreadAction::ProjectConversation(id.clone()), w, cx),
                        Some(_) => {}
                        None => this.expand_project(&toggle, !expanded, cx),
                    },
                    cx,
                )
            });
        let mut line = div().w_full().flex().items_center().gap(px(2.)).child(title);
        if let Some(project) = group.project {
            let toggle = project.id.clone();
            let id = format!("project-disclosure:{toggle}");
            let action = if expanded { "Collapse" } else { "Expand" };
            let disclosure = style::icon_button(
                SharedString::from(id.clone()),
                if expanded { "chevron-down" } else { "chevron-right" },
                format!("{action} {name}"),
                true,
                p,
            )
            .aria_expanded(expanded)
            .aria_description(project.primary.clone())
            .track_focus(&controls.push(&id, group.id, true, cx))
            .child(tracked(&self.frame, id, in_thread_area))
            .map(|button| {
                activate_button(
                    button,
                    move |this, _, cx| this.expand_project(&toggle, !expanded, cx),
                    cx,
                )
            });
            line = line.child(disclosure);
        }
        let shortcut = requests::Kind::project(group, expanded);
        let project = group.id.unwrap_or("none");
        let focused = controls
            .focused
            .as_deref()
            .and_then(|id| id.strip_prefix("project-")?.split_once(':'))
            .filter(|(_, key)| *key == project)
            .map(|(name, _)| name.to_owned());
        let mut below = Vec::new();
        for kind in requests::Kind::ALL {
            let current = shortcut == Some(kind);
            if !current && focused.as_deref() != Some(kind.name()) {
                continue;
            }
            let id = format!("project-{}:{project}", kind.name());
            let focus = controls.push_if(&id, group.id, true, current && controller.state.connected(), cx);
            let button = self
                .activity_button(
                    kind,
                    kind.targets(&group.activity),
                    requests::Scope::Project(&id, &name),
                    p,
                    window,
                    cx,
                )
                .track_focus(&focus)
                .child(tracked(&self.frame, id, in_thread_area));
            if controls.narrow || !current {
                below.push(button.into_any_element());
            } else {
                line = line.child(button);
            }
        }
        if !expanded && shortcut.is_none() {
            let summary = group.activity.draft_count().or_else(|| {
                let count = group.threads.len();
                let unit = if count == 1 { "thread" } else { "threads" };
                (count > 0).then(|| format!("{count} {unit}"))
            });
            if let Some(label) = summary {
                let count = div()
                    .id(SharedString::from(format!("project-activity:{project}")))
                    .role(Role::Label)
                    .aria_label(label.clone())
                    .flex_none()
                    .px(px(5.))
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(label);
                if controls.narrow {
                    below.push(count.into_any_element());
                } else {
                    line = line.child(count);
                }
            }
        }
        if let Some(project) = group.project {
            let id = &project.id;
            let add = format!("new-thread-in:{id}");
            let start = ThreadAction::NewInProject(id.clone());
            let enter = start.clone();
            let plus = style::icon_button(
                SharedString::from(add.clone()),
                "plus",
                format!("New thread in {}", project.name),
                ready,
                p,
            )
            .track_focus(&controls.push_if(&add, Some(id), true, ready, cx))
            .aria_description(project.primary.clone())
            .aria_keyshortcuts("Control+Shift+N")
            .aria_disabled(!ready)
            .child(tracked(&self.frame, add, in_thread_area))
            .on_click(cx.listener(move |this, _, w, cx| {
                if ready {
                    this.action(start.clone(), w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if ready {
                    this.action(enter.clone(), w, cx);
                }
            }));
            line = line.child(plus);
            let options = self.project_options(project, controls, p, cx);
            if controls.narrow {
                let summary = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .children(below.drain(..))
                    .child(options);
                below.push(summary.into_any_element());
            } else {
                line = line.child(options);
            }
        }
        let mut panel = div().w_full().flex_none().flex().flex_col();
        if renaming {
            panel = panel.child(self.project_name_field(p, cx));
        } else {
            panel = panel.child(line);
            for item in below {
                panel = panel.child(div().w_full().pl(px(22.)).flex().items_center().child(item));
            }
        }
        let mut status = div()
            .w_full()
            .pl(px(38.))
            .h(p.grow(25.))
            .flex()
            .items_center()
            .gap(px(6.));
        if !expanded && let Some((id, current)) = &group.current {
            let title = format!("Current · {current}");
            let number = group
                .title_hints(agent::unix_now(), crowbar_ui::time_format::current(cx))
                .get(id)
                .map(|hint| format!("#{}", hint.number));
            let label = number
                .as_ref()
                .map_or_else(|| title.clone(), |n| format!("{title} {n}"));
            status = status.child(
                div()
                    .id(SharedString::from(format!("project-current:{project}")))
                    .role(Role::Label)
                    .aria_label(label)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(style::SMALL))
                    .child(div().min_w_0().text_ellipsis().child(title))
                    .when_some(number, |d, n| d.child(div().flex_none().child(n))),
            );
        }
        if expanded && let Some(project) = group.project {
            let id = &project.id;
            let detail = format!("project-details:{id}");
            let path = display_folder_path(&project.primary, controller.project.browse_home.as_deref());
            let tip = format!("Project details · {}", project.primary);
            let action = ThreadAction::InspectProject(id.clone());
            let enter = action.clone();
            let enabled = ready && controller.state.connected();
            status = status.pl(px(18.)).mb(px(4.)).child(
                div()
                    .id(SharedString::from(detail.clone()))
                    .role(Role::Button)
                    .aria_label(format!("Inspect project {}, {}", project.name, project.primary))
                    .aria_disabled(!enabled)
                    .track_focus(&controls.push_if(&detail, Some(id), true, enabled, cx))
                    .tab_index(0)
                    .relative()
                    .min_w_0()
                    .flex_1()
                    .px(px(4.))
                    .h(p.grow(25.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(style::SMALL))
                    .when(enabled, |r| {
                        r.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    })
                    .child(p.icon(crowbar_ui::Icon::Info, p.muted, 14.).flex_none())
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .font(literal_font(p.mono))
                            .text_size(p.mono.px(style::SMALL))
                            .text_ellipsis()
                            .child(path),
                    )
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    .child(tracked(&self.frame, detail, in_thread_area))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if enabled {
                            this.action(action.clone(), w, cx);
                        }
                    }))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        if enabled {
                            this.action(enter.clone(), w, cx);
                        }
                    })),
            );
        }
        let show_status = if expanded {
            group.project.is_some()
        } else {
            group.current.is_some()
        };
        if show_status { panel.child(status) } else { panel }
    }

    pub(super) fn thread_rows(
        &mut self,
        controller: &AgentRenderSnapshot,
        sidebar_width: Option<f32>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &controller.state;
        let ready = state.may_leave() && !controller.project.saving;
        let now = agent::unix_now();
        let query = self.filter_input.read(cx).text().trim().to_string();
        let in_thread_area = sidebar_width.is_none();
        let nav = self.navigation_mut();
        nav.in_thread_area = in_thread_area;
        let returning = nav.returning_row();
        let targets = if nav.query == query && !nav.focus_first && nav.restore_focus.is_none() && returning.is_none() {
            nav.targets(window)
        } else {
            HashMap::new()
        };
        if nav.query != query {
            nav.search_folded.clear();
            nav.query.clone_from(&query);
            if nav.restore_offset.is_none() {
                nav.dirty = true;
                nav.sidebar.set_offset(Point::default());
            }
        }
        let mut controls = Controls {
            narrow: sidebar_width.is_some_and(|width| width < 320.),
            focused: nav
                .rows
                .iter()
                .find(|row| nav.keeps_focus(&row.focus, window))
                .map(|row| row.id.clone()),
            previous: std::mem::take(&mut nav.rows)
                .into_iter()
                .map(|r| (r.id, r.focus))
                .collect(),
            visible: Vec::new(),
        };
        let groups = rows::groups(controller, &query);
        if let Some(id) = returning.filter(|id| id == "filter" || !groups.is_empty()) {
            nav.restore_focus = Some(id);
        }
        if groups.is_empty() {
            let says = if !query.is_empty() {
                format!("No thread has “{query}” in its title or folder.")
            } else if state.connected() {
                "Your threads will show here, newest first.".to_string()
            } else {
                "The Agent is not reachable. Reconnecting automatically…".to_string()
            };
            return div()
                .px(px(10.))
                .text_size(p.interface.px(style::UI))
                .line_height(p.interface.line(20.))
                .text_color(rgb(p.muted))
                .child(says)
                .into_any_element();
        }
        let mut list = div()
            .id(if in_thread_area {
                "thread-list"
            } else {
                "thread-list-beside"
            })
            .role(Role::List)
            .aria_label("Threads")
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.));
        let child_notes = rows::child_activity(state.threads(), &controller.draft_threads, &controller.stopping);
        let restoring = self.navigation().restore_focus.as_deref().and_then(|key| {
            ["thread:", "thread-details:"]
                .iter()
                .find_map(|prefix| key.strip_prefix(prefix))
        });
        for mut group in groups {
            let hints = self.navigation().expanded(group.key()).then(|| {
                let pages = self.navigation().pages.get(group.key()).copied().unwrap_or(0);
                let targets = targets.get(group.key()).map_or(&[][..], Vec::as_slice);
                let hints = group.title_hints(now, crowbar_ui::time_format::current(cx));
                group.page(query.is_empty().then_some(pages), targets, restoring);
                hints
            });
            let mut section = self.project_heading(&group, controller, &mut controls, p, window, cx);
            if let Some(hints) = hints {
                let primary = group.project.map(|project| project.primary.as_str());
                for draft in &group.drafts {
                    let model_name = draft
                        .model
                        .as_deref()
                        .and_then(|model| state.offered_model_label(draft.instance.as_deref(), model));
                    let row = rows::draft_row(draft, state.instances(), &controller.project.saved, model_name);
                    let place = RowPlace {
                        id: &draft.id,
                        hint: hints.get(draft.id.as_str()),
                        project: group.id,
                        draft: true,
                        current: controller.active_unsent.as_ref() == Some(&draft.id),
                        enabled: ready,
                        folder: Some(draft.folder().unwrap_or("Home folder")).filter(|path| Some(*path) != primary),
                        model: draft.model.as_deref(),
                        effort: draft.effort.as_deref(),
                        state,
                    };
                    section = section.child(self.compact_row(row, place, &mut controls, p, cx));
                }
                for thread in &group.threads {
                    let parent = query.is_empty() && state.beside_parent() == Some(thread.thread.as_str());
                    let model_name = thread
                        .model
                        .as_deref()
                        .and_then(|model| state.offered_model_label(thread.instance.as_deref(), model));
                    let mut row = rows::thread_row(
                        thread,
                        state.instances(),
                        model_name,
                        &controller.project.saved,
                        state.waits_note(&thread.thread),
                        controller.looked_at.as_ref() == Some(&thread.thread),
                        now,
                    )
                    .with_stop(controller.stopping.contains(&thread.thread))
                    .with_child_activity(child_notes.get(thread.thread.as_str()), thread.updated, now)
                    .with_draft(controller.draft_threads.contains(&thread.thread));
                    if thread.project.as_deref() != group.id {
                        row.project = group.name(&controller.project.saved);
                        row.has_project = group.id.is_some();
                    }
                    let place = RowPlace {
                        id: &thread.thread,
                        hint: hints.get(thread.thread.as_str()),
                        project: group.id,
                        draft: false,
                        current: parent || group.selected == Some(thread.thread.as_str()),
                        enabled: ready && state.connected(),
                        folder: Some(if thread.cwd.is_empty() {
                            "Home folder"
                        } else {
                            &thread.cwd
                        })
                        .filter(|path| Some(*path) != primary),
                        model: thread.model.as_deref(),
                        effort: thread.effort.as_deref(),
                        state,
                    };
                    section = section.child(self.compact_row(row, place, &mut controls, p, cx));
                }
                if let Some(next) = group.more {
                    section = section.child(self.more_button(&group, next, &mut controls, p, cx));
                }
            }
            list = list.child(section);
        }
        self.navigation_mut().rows = controls.visible;
        list.into_any_element()
    }

    pub(in crate::drawer) fn track_list_target(
        &mut self,
        frame: &super::ControlFrame,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scroll = self.list_scroll().clone();
        let pointer = window.mouse_position();
        let nav = self.navigation_mut();
        let changed = nav.list_revision != revision;
        nav.list_revision = revision;
        nav.pointer = None;
        if nav.focus_first || nav.restore_offset.is_some() || nav.rows.is_empty() {
            return;
        }
        let under = scroll
            .bounds()
            .contains(&pointer)
            .then(|| frame.controls.iter().find(|(_, bounds, _)| bounds.contains(&pointer)))
            .flatten();
        let nav = self.navigation_mut();
        if let Some((id, _, _)) = under
            && nav.rows.iter().any(|row| row.id == *id)
        {
            nav.pointer = Some(id.clone());
        }
        if !changed {
            return;
        }
        let Some(id) = nav
            .pointer
            .as_ref()
            .or_else(|| nav.focused(window).map(|i| &nav.rows[i].id))
        else {
            return;
        };
        let Some((id, bounds, _)) = frame.controls.iter().find(|(key, _, _)| key == id) else {
            return;
        };
        let (id, top) = (id.clone(), bounds.top());
        let offset = scroll.offset();
        let next = self.frame.clone();
        window.defer(cx, move |window, _| {
            if scroll.offset() == offset
                && let Some((_, bounds, _)) = next.borrow().controls.iter().find(|(key, _, _)| *key == id)
                && bounds.top() != top
            {
                let y = (offset.y + top - bounds.top()).clamp(-scroll.max_offset().y, px(0.));
                if y != offset.y {
                    scroll.set_offset(point(offset.x, y));
                    window.refresh();
                }
            }
        });
    }

    pub(in crate::drawer) fn save_position(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.navigation_mut().save_pending, true) {
            return;
        }
        let surface = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = surface.update(cx, |this, cx| {
                this.navigation_mut().save_pending = false;
                if this.navigation().choosing_request()
                    || this.model.read(cx).agent.visiting_activity()
                    || this.navigation().thread_menu.is_some()
                    || this.renaming.is_some()
                {
                    return;
                }
                this.remember_list(Some(window), cx);
                if !this.model.read(cx).agent.state().list_view() {
                    this.remember_place(Some(window), cx);
                }
            });
        });
    }

    fn show_more(&mut self, key: &str, (first, last): &(String, String), cx: &mut Context<Self>) {
        let nav = self.navigation_mut();
        let pages = nav.pages.entry(key.to_string()).or_default();
        *pages = pages.saturating_add(1);
        nav.dirty = true;
        nav.restore_focus = Some(format!("thread:{first}"));
        nav.page_end = Some(format!("thread:{last}"));
        cx.notify();
    }

    fn more_button(
        &self,
        group: &rows::Group<'_>,
        (first, last): (&str, &str),
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("show-more:{}", group.id.unwrap_or("none"));
        let key = group.key().to_owned();
        let next = (first.to_owned(), last.to_owned());
        div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label("Show more")
            .track_focus(&controls.push(&id, group.id, false, cx))
            .tab_index(0)
            .relative()
            .w_full()
            .flex_none()
            .min_h(p.grow(style::CONTROL))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(style::accent_ink(p)))
            .child(icon("chevron-down", style::accent_ink(p), 12.))
            .child("Show more")
            .child(tracked(&self.frame, id, self.navigation().in_thread_area))
            .map(|button| activate_button(button, move |this, _, cx| this.show_more(&key, &next, cx), cx))
    }
}

#[cfg(test)]
mod tests {
    // Named one by one: GPUI's own `test` would stand in for Rust's.
    use super::{
        COPY_WIDTH, Dimmed, HarnessMark, MENU_EDGE, MenuEntry, MenuItem, MenuMeasure, copy_menu_beside,
        copy_open_after_press, harness_tip, place_copy_menu, place_menu, step_row, title_was_typed,
    };

    fn entries(enabled: &[bool]) -> Vec<MenuEntry> {
        enabled
            .iter()
            .map(|&enabled| MenuEntry {
                item: MenuItem::Rename,
                label: "x",
                enabled,
                danger: false,
            })
            .collect()
    }

    #[test]
    fn the_keys_move_over_what_cannot_be_taken_and_stop_at_the_ends() {
        let menu = entries(&[true, false, true, true, false]);
        assert_eq!(step_row(&menu, None, true), Some(0));
        assert_eq!(step_row(&menu, None, false), Some(3));
        assert_eq!(step_row(&menu, Some(0), true), Some(2));
        assert_eq!(step_row(&menu, Some(2), false), Some(0));
        assert_eq!(step_row(&menu, Some(3), true), Some(3), "the last item it can take");
        assert_eq!(step_row(&menu, Some(0), false), Some(0));
        assert_eq!(step_row(&entries(&[false, false]), None, true), None);
        assert_eq!(step_row(&[], None, true), None);
    }

    #[test]
    fn a_menu_opens_at_the_pointer_and_stays_inside_the_surface() {
        assert_eq!(place_menu((100., 200.), (216., 210.), (900., 800.)), (100., 200.));
        assert_eq!(place_menu((400., 780.), (216., 210.), (420., 800.)), (196., 582.));
        assert_eq!(place_menu((-20., -5.), (216., 210.), (420., 800.)), (8., 8.));
    }

    #[test]
    fn the_copy_menu_opens_beside_the_menu_or_over_it_where_there_is_no_room() {
        let measure = MenuMeasure::new(super::Palette::default());
        assert_eq!(
            place_copy_menu((100., 200.), 305., 3, (900., 800.), measure),
            (312., 299.)
        );
        assert_eq!(
            place_copy_menu((676., 200.), 305., 3, (900., 800.), measure),
            (512., 299.)
        );
        let (x, y) = place_copy_menu((100., 200.), 305., 3, (420., 800.), measure);
        assert_eq!((x, y), (124., 335.));
        assert!(x + COPY_WIDTH + MENU_EDGE <= 420.);
        // Hover only opens beside the menu; overlapping it would cover Archive and Delete.
        assert_eq!(copy_menu_beside(100., 900., measure), Some(312.));
        assert_eq!(copy_menu_beside(676., 900., measure), Some(512.));
        assert_eq!(copy_menu_beside(100., 420., measure), None);
        assert!(copy_open_after_press(true, true));
        assert!(copy_open_after_press(true, false));
        assert!(copy_open_after_press(false, false));
        assert!(!copy_open_after_press(false, true));
    }

    #[test]
    fn only_running_work_uses_the_live_accent_among_drafts_and_queued_messages() {
        use super::{Stand, stand_color};
        for theme in crowbar_theme::builtin_themes() {
            let p = super::Palette::from_colors(&theme.colors);
            assert_eq!(stand_color(&Stand::Working, p), p.focus, "{}", theme.id);
            assert_eq!(stand_color(&Stand::Draft, p), p.muted, "{}", theme.id);
            assert_eq!(stand_color(&Stand::Queued, p), p.text, "{}", theme.id);
        }
    }

    #[test]
    fn a_harness_icons_letters_read_on_its_accent_and_its_tip_says_why_it_is_dim() {
        assert_eq!(
            crowbar_theme::contrast_fg(0x49d7e8),
            0x080d12,
            "dark ink on a light accent"
        );
        assert_eq!(
            crowbar_theme::contrast_fg(0x1f3a5f),
            0xf4f7f9,
            "light ink on a dark one"
        );
        let mark = |dimmed| HarnessMark {
            kind: None,
            letters: "CC".into(),
            name: "Claude Work".into(),
            accent: None,
            show_badge: false,
            dimmed,
        };
        for theme in crowbar_theme::builtin_themes() {
            let p = super::Palette::from_colors(&theme.colors);
            for state in [Some(Dimmed::Off), Some(Dimmed::Removed), None] {
                for accent in [None, Some(0xd97757), Some(0x637693)] {
                    let icon = HarnessMark { accent, ..mark(state) };
                    let (tile, ink) = super::monogram_colors(&icon, p.canvas, p);
                    assert!(
                        crowbar_theme::contrast_ratio(tile, ink) >= 4.5,
                        "{} {state:?} {accent:?}",
                        theme.id
                    );
                }
            }
        }
        assert_eq!(harness_tip(&mark(None)), "Claude Work");
        assert_eq!(harness_tip(&mark(Some(Dimmed::Off))), "Claude Work is off");
        assert_eq!(harness_tip(&mark(Some(Dimmed::Removed))), "Claude Work was removed");
    }

    #[gpui::test]
    fn a_picture_in_a_move_keeps_the_saved_accent_after_the_instance_is_removed(cx: &mut gpui::TestAppContext) {
        use crowbar_protocol::lever::HarnessKind;
        use gpui::{px, size};
        use std::{cell::Cell, rc::Rc};

        struct Divider(HarnessMark, Rc<Cell<bool>>);

        impl gpui::Render for Divider {
            fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
                let measured = self.1.clone();
                let palette = super::Palette::default();
                super::harness_icon(&self.0, 13., palette.canvas, palette).on_children_prepainted(
                    move |bounds, _, _| {
                        assert_eq!(bounds.len(), 2);
                        assert_eq!(bounds[0].size, size(px(13.), px(13.)));
                        assert_eq!(bounds[1].size, size(px(6.), px(6.)));
                        measured.set(true);
                    },
                )
            }
        }

        let mark = super::rows::move_endpoint_mark("old", "Old", Some(HarnessKind::Antigravity), Some("#387ada"), &[]);
        assert_eq!(mark.accent, Some(0x387ada));
        let measured = Rc::new(Cell::new(false));
        let (_, cx) = cx.add_window_view(|_, _| Divider(mark, measured.clone()));
        cx.run_until_parked();
        assert!(measured.get());
    }

    #[test]
    fn a_title_field_left_as_it_opened_names_nothing() {
        assert!(!title_was_typed("Fix the list", "Fix the list"));
        assert!(
            !title_was_typed("Fix the list", "  Fix  the list "),
            "spaces are not a new title"
        );
        assert!(title_was_typed("Fix the list", "Fix the thread list"));
        assert!(title_was_typed("Fix the list", ""));
    }
}
