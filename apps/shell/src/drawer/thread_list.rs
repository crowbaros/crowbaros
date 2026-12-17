// SPDX-License-Identifier: MIT
mod requests;
use gpui::{prelude::FluentBuilder as _, *};
pub(super) use requests::control_id as request_control;
use std::collections::{HashMap, HashSet};

use super::{
    AgentSurface,
    rows::{self, Dimmed, HarnessMark, MenuEntry, MenuItem, Stand, ThreadRow},
    style, tracked,
};
use crate::{
    agent::{self, AgentIntent, AgentRenderSnapshot, CopyWhat, ThreadAction, display_folder_path},
    theme::Palette,
    ui::{SendMessage, icon},
};

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) sidebar: ScrollHandle,
    pub(super) focus_first: bool,
    pub(super) settings_return: Option<String>,
    chooser: Option<requests::Chooser>,
    waiting: Option<FocusHandle>,
    expanded: HashSet<String>,
    details: HashSet<String>,
    search_folded: HashSet<String>,
    query: String,
    restore_focus: Option<String>,
    restore_offset: Option<i32>,
    last_focus: Option<String>,
    rows: Vec<ListControl>,
    pub(super) in_thread_area: bool,
}

struct ListControl {
    id: String,
    focus: FocusHandle,
    project: Option<String>,
    heading: bool,
}

impl Navigation {
    pub(super) fn from_place(place: agent::controller::ListPlace) -> Self {
        Self {
            expanded: place.expanded,
            details: place.details,
            restore_offset: Some(place.offset),
            restore_focus: place.focus,
            ..Self::default()
        }
    }

    pub(super) fn restore_position(&mut self, place: &agent::controller::ListPlace) {
        self.restore_focus.clone_from(&place.focus);
        self.restore_offset = Some(place.offset);
    }

    pub(super) fn place(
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
            filter: filter.read(cx).text().to_owned(),
            offset: f32::from(self.sidebar.offset().y).round() as i32,
            focus,
        }
    }

    fn expanded(&self, id: &str) -> bool {
        if self.query.is_empty() {
            self.expanded.contains(id) != id.is_empty()
        } else {
            !self.search_folded.contains(id)
        }
    }

    pub(super) fn restore_project_row(&mut self, window: &mut Window, cx: &mut Context<AgentSurface>) -> bool {
        let Some(source) = self.settings_return.take() else {
            return false;
        };
        let Some(row) = self.rows.iter().find(|row| row.id == source) else {
            return false;
        };
        window.focus(&row.focus, cx);
        true
    }

    pub(super) fn focused(&self, window: &Window) -> Option<usize> {
        self.rows.iter().position(|row| row.focus.is_focused(window))
    }
}

struct Controls {
    focused: Option<String>,
    previous: HashMap<String, FocusHandle>,
    visible: Vec<ListControl>,
}

impl Controls {
    fn push(&mut self, id: &str, project: Option<&str>, heading: bool, cx: &mut Context<AgentSurface>) -> FocusHandle {
        let focus = self.previous.remove(id).unwrap_or_else(|| cx.focus_handle());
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
const MENU_PAD: f32 = 6.;
/// A rule between two groups of items, with the room around it.
const MENU_GROUP_GAP: f32 = 8.;
/// The room kept between a menu and the surface's edge.
const MENU_EDGE: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
enum RowKind {
    Thread,
    Draft,
    Project { source: String },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThreadMenu {
    id: String,
    kind: RowKind,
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
fn menu_height(groups: &[Vec<MenuEntry>]) -> f32 {
    let items: usize = groups.iter().map(Vec::len).sum();
    2. * MENU_PAD + items as f32 * MENU_ITEM + groups.len().saturating_sub(1) as f32 * MENU_GROUP_GAP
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
pub(crate) fn place_copy_menu(menu: (f32, f32), copy_row_top: f32, size: (f32, f32), within: (f32, f32)) -> (f32, f32) {
    match copy_menu_beside(menu.0, size.0, within.0) {
        Some(x) => place_menu((x, copy_row_top - MENU_PAD), size, within),
        None => place_menu((menu.0 + 24., copy_row_top + MENU_ITEM), size, within),
    }
}

/// Where the menu Copy opens starts when it has room beside the menu, to
/// its right or else its left. With none, it opens over the menu's own
/// items, and so only when the person asks for it.
pub(crate) fn copy_menu_beside(menu_left: f32, width: f32, within: f32) -> Option<f32> {
    let right = menu_left + MENU_WIDTH - 4.;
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

/// Whether the person changed the title in the field it is named in.
pub(crate) fn title_was_typed(opened_with: &str, now: &str) -> bool {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    words(opened_with) != words(now)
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
            .font_family("IBM Plex Mono")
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
    project: Option<&'a str>,
    draft: bool,
    current: bool,
    enabled: bool,
    folder: &'a str,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    state: &'a agent::AgentState,
}

fn stand_color(stand: &Stand, p: Palette) -> u32 {
    match stand {
        Stand::Waiting => p.warning(),
        Stand::Working | Stand::Queued => p.focus,
        Stand::Failed => p.danger(),
        Stand::Done => p.success(),
        Stand::Draft => style::accent_ink(p),
        Stand::Ago(_) => p.muted,
    }
}

impl AgentSurface {
    fn toggle_details(&mut self, id: &str, expanded: bool, cx: &mut Context<Self>) {
        if expanded {
            self.navigation_mut().details.insert(id.to_owned());
        } else {
            self.navigation_mut().details.remove(id);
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
        let renaming = !draft && self.renaming.as_deref() == Some(id);
        let kind = if draft { RowKind::Draft } else { RowKind::Thread };
        let menu_open = self
            .thread_menu
            .as_ref()
            .is_some_and(|menu| menu.id == id && menu.kind == kind);
        let control = if draft { id.to_owned() } else { format!("thread:{id}") };
        let open = if draft {
            ThreadAction::OpenDraft(id.to_owned())
        } else {
            ThreadAction::Open(id.to_owned())
        };
        let click = open.clone();
        let menu_id = id.to_owned();
        let key_id = id.to_owned();
        let fill = style::hover_fill(p);
        let expanded = self.navigation().details.contains(id);
        let title = row.title.clone();
        let status = match row.stand {
            Stand::Waiting => "Waiting",
            Stand::Done => "Unread",
            _ => row.stand.label(),
        };
        let primary = div()
            .id(SharedString::from(format!("thread-{id}")))
            .role(Role::ListItem)
            .aria_label(row.name())
            .aria_description(if current {
                "Current thread. Right arrow for details."
            } else {
                "Right arrow for details."
            })
            .aria_disabled(!enabled)
            .track_focus(&controls.push(&control, project, false, cx))
            .tab_index(0)
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .pl(px(8.))
            .pr(px(3.))
            .border_1()
            .border_color(transparent_black())
            .rounded(px(style::RADIUS_S))
            .focus(move |s| s.border_color(rgb(p.focus)))
            .when(enabled && !renaming, |r| {
                r.cursor_pointer().hover(move |s| s.bg(rgb(fill)))
            })
            .when(!enabled, |r| r.opacity(0.55))
            .flex()
            .items_center()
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
                        .h(px(24.))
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
            .when(!renaming, |r| {
                r.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(style::UI))
                        .font_weight(if current || row.unread {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(rgb(if row.titling { p.muted } else { p.text }))
                        .child(title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(stand_color(&row.stand, p)))
                        .child(status.to_owned()),
                )
            })
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(title.clone(), p)).into())
            .child(tracked(&self.frame, control, in_thread_area))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled && this.renaming.is_none() {
                    this.action(click.clone(), w, cx);
                }
            }))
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
                if this.renaming.is_some() || this.thread_menu.is_some() {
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
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if this.renaming.is_some() {
                    this.finish_rename(true, w, cx);
                } else if enabled {
                    this.action(open.clone(), w, cx);
                }
            }));
        let mut line = div()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .when(current || menu_open, |line| line.bg(rgb(fill)))
            .child(primary);
        if !renaming && !draft && row.stand.active() {
            let stop = format!("stop-thread:{id}");
            let tip = format!("Stop {}", row.title);
            let intent = AgentIntent::StopListed(id.to_owned());
            let enter = intent.clone();
            line = line.child(
                div()
                    .id(SharedString::from(stop.clone()))
                    .role(Role::Button)
                    .aria_label(tip.clone())
                    .aria_disabled(!place.state.connected())
                    .track_focus(&controls.push(&stop, project, false, cx))
                    .relative()
                    .tab_index(0)
                    .flex_none()
                    .size(px(26.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::mix(p.canvas, p.danger(), 0.16))))
                    .child(div().size(px(9.)).rounded(px(2.)).bg(rgb(p.danger())))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    .child(tracked(&self.frame, stop, in_thread_area))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.dispatch_intent(intent.clone(), w, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.dispatch_intent(enter.clone(), w, cx);
                    })),
            );
        }
        if !renaming {
            let detail = format!("thread-details:{id}");
            let key_id = id.to_owned();
            let click_id = key_id.clone();
            line = line.child(
                style::icon_button(
                    SharedString::from(detail.clone()),
                    if expanded { "chevron-down" } else { "chevron-right" },
                    format!("Details for {}", row.title),
                    true,
                    p,
                )
                .aria_expanded(expanded)
                .track_focus(&controls.push(&detail, project, false, cx))
                .child(tracked(&self.frame, detail, in_thread_area))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_details(&click_id, !expanded, cx)))
                .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                    cx.stop_propagation();
                    this.toggle_details(&key_id, !expanded, cx);
                })),
            );
        }
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(line)
            .when(expanded && !renaming, |r| {
                r.child(self.row_details(&row, &place, controls, p, cx))
            })
    }

    fn row_details(
        &self,
        row: &ThreadRow,
        place: &RowPlace<'_>,
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut lines = vec![
            row.title.clone(),
            harness_tip(&row.harness),
            format!("Model {}", row.model),
            row.stand.label().to_owned(),
        ];
        if let Some(model) = place.model.filter(|m| *m != row.model) {
            lines.push(model.to_owned());
        }
        if let Some(effort) = place.effort {
            lines.push(format!("Effort {effort}"));
        }
        lines.push(place.folder.to_owned());
        lines.extend(row.notes.iter().cloned());
        lines.extend(row.reviews.iter().map(|(_, note)| note.clone()));
        let mut detail = div()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .text_color(rgb(p.muted))
            .text_size(px(style::SMALL))
            .line_height(px(17.))
            .children(lines.into_iter().enumerate().map(|(index, line)| {
                div()
                    .id(SharedString::from(format!("detail-{}-{index}", place.id)))
                    .role(Role::Label)
                    .aria_label(line.clone())
                    .w_full()
                    .whitespace_normal()
                    .when(index == 0, |d| {
                        d.text_color(rgb(p.text)).font_weight(FontWeight::MEDIUM)
                    })
                    .when(index == 1, |d| {
                        d.flex()
                            .items_center()
                            .gap(px(6.))
                            .child(harness_icon(&row.harness, 14., p.canvas, p))
                    })
                    .child(line)
            }));
        if !place.draft {
            for wait in place.state.waits_of(place.id) {
                detail = detail.child(div().w_full().child(wait.what.clone()));
            }
            for child in place.state.threads().iter().filter(|child| {
                !child.archived
                    && (child
                        .parent
                        .as_ref()
                        .is_some_and(|parent| !parent.independent && parent.thread == place.id)
                        || child
                            .side
                            .as_ref()
                            .is_some_and(|side| !side.independent && side.thread == place.id))
            }) {
                let control = format!("attached:{}", child.thread);
                let action = ThreadAction::Open(child.thread.clone());
                let enter = action.clone();
                let mut name = rows::row_title_or_untitled(&child.title);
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
                        .track_focus(&controls.push(&control, place.project, false, cx))
                        .relative()
                        .tab_index(0)
                        .py(px(4.))
                        .px(px(4.))
                        .w_full()
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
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
        }
        detail
    }

    fn expand_project(&mut self, id: &str, expanded: bool, cx: &mut Context<Self>) {
        let nav = self.navigation_mut();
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

    pub(super) fn focus_list_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(offset) = self.navigation_mut().restore_offset.take() {
            self.list_scroll().set_offset(point(px(0.), px(offset as f32)));
        }
        if std::mem::take(&mut self.navigation_mut().focus_first) {
            self.navigation_mut().restore_focus = None;
            self.list_scroll().set_offset(Point::default());
            if let Some(first) = self.navigation().rows.first() {
                window.focus(&first.focus, cx);
            }
        } else if let Some(id) = self.navigation_mut().restore_focus.take() {
            if id == "filter" {
                window.focus(&self.filter_input.focus_handle(cx), cx);
            } else if let Some(item) = self.navigation().rows.iter().find(|r| r.id == id) {
                window.focus(&item.focus, cx);
            }
        }
        self.navigation_mut().last_focus = self
            .navigation()
            .focused(window)
            .map(|i| self.navigation().rows[i].id.clone());
    }

    fn focus_list_row(&self, row: &ListControl, w: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.list_scroll();
        let area = scroll.bounds();
        if let Some((_, bounds, _)) = self.frame.borrow().controls.iter().find(|(key, _, _)| *key == row.id) {
            let delta = if bounds.top() < area.top() {
                area.top() - bounds.top()
            } else {
                (area.bottom() - bounds.bottom()).min(px(0.))
            };
            let mut offset = scroll.offset();
            offset.y += delta;
            scroll.set_offset(offset);
        }
        w.focus(&row.focus, cx);
    }

    pub(super) fn list_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        let focused = self.navigation().focused(w);
        if key == "left"
            && modifiers.alt
            && !modifiers.control
            && !modifiers.shift
            && !modifiers.platform
            && self.model.read(cx).agent.render_snapshot().back_from_request
        {
            if !event.is_held {
                self.action(ThreadAction::BackFromRequest, w, cx);
            }
            return true;
        }
        if modifiers.control && !modifiers.alt && !modifiers.platform && matches!(key, "l" | "n") {
            if event.is_held {
                return true;
            }
            if key == "l" && modifiers.shift {
                let activity = rows::Activity::all(self.model.read(cx).agent.state().threads());
                self.show_requests(&activity.links, w, cx);
                return true;
            }
            let action = if key == "l" {
                self.navigation_mut().focus_first = true;
                if !self.navigation().in_thread_area
                    && !self.navigation().rows.is_empty()
                    && style::layout_for(w.viewport_size().width.into()) == style::Layout::Split
                {
                    self.focus_list_start(w, cx);
                    return true;
                }
                ThreadAction::List
            } else if modifiers.shift {
                let state = self.model.read(cx).agent.state();
                let project = if let Some(index) = focused {
                    self.navigation().rows[index].project.clone()
                } else {
                    state.draft_project().map(|p| p.id.clone()).or_else(|| {
                        state
                            .threads()
                            .iter()
                            .find(|t| Some(t.thread.as_str()) == state.thread())
                            .and_then(|t| t.project.clone())
                    })
                };
                project.map_or(
                    ThreadAction::FindDestination { new_thread: true },
                    ThreadAction::NewInProject,
                )
            } else {
                ThreadAction::New
            };
            self.action(action, w, cx);
            return true;
        }
        let Some(index) = focused else { return false };
        let row = &self.navigation().rows[index];
        if row.heading
            && (key == "menu" || key == "f10" && modifiers.shift)
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform
            && let Some(id) = row.project.clone()
        {
            let source = row.id.clone();
            let at = self.row_corner(&source);
            self.open_row_menu(id, RowKind::Project { source }, at, w, cx);
            return true;
        }
        if modifiers.modified() {
            return false;
        }
        match key {
            "up" | "down" | "home" | "end" => {
                let rows = &self.navigation().rows;
                let vertical = |r: &&ListControl| !r.id.starts_with("project-options:");
                let next = match key {
                    "up" => rows[..index].iter().rev().find(vertical),
                    "home" => rows.first(),
                    "end" => rows.iter().rev().find(vertical),
                    _ => rows[index + 1..].iter().find(vertical),
                };
                if let Some(next) = next {
                    self.focus_list_row(next, w, cx);
                }
                self.navigation_mut().settings_return = None;
            }
            "left" | "right" if row.heading => {
                let id = row.project.clone();
                if let Some(first) = self.navigation().rows.iter().find(|r| r.heading && r.project == id) {
                    self.focus_list_row(first, w, cx);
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
        in_thread_area: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = group.key();
        let expanded = self.navigation().expanded(key);
        let ready = !controller.state.is_busy() && !controller.project.saving;
        let name = group.name(&controller.project.saved);
        let heading = format!("project-heading:{}", group.id.unwrap_or("none"));
        let click = key.to_owned();
        let enter = key.to_owned();
        let description = group
            .project
            .map_or_else(|| name.clone(), |project| project.primary.clone());
        let tip = description.clone();
        let context_source = heading.clone();
        let title = div()
            .id(SharedString::from(heading.clone()))
            .role(Role::Button)
            .aria_label(name)
            .aria_description(description)
            .when_some(group.project, |title, project| {
                let context_id = project.id.clone();
                title.aria_keyshortcuts("Shift+F10").on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.open_row_menu(
                            context_id.clone(),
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
            .aria_expanded(expanded)
            .track_focus(&controls.push(&heading, group.id, true, cx))
            .tab_index(0)
            .relative()
            .min_w_0()
            .flex_1()
            .h(px(style::CONTROL))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(move |s| s.border_dashed().border_color(rgb(p.focus)))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .child(icon(if expanded { "chevron-down" } else { "chevron-right" }, p.muted, 12.).flex_none())
            .when(group.project.is_some(), |r| {
                r.child(icon("folder", p.muted, 14.).flex_none())
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_size(px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child(group.name(&controller.project.saved)),
            )
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
            .child(tracked(&self.frame, heading, in_thread_area))
            .on_click(cx.listener(move |this, _, _, cx| this.expand_project(&click, !expanded, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                cx.stop_propagation();
                this.expand_project(&enter, !expanded, cx);
            }));
        let mut line = div().w_full().flex().items_center().gap(px(2.)).child(title);
        let id = format!("project-waiting:{}", group.id.unwrap_or("none"));
        let show_requests = !group.activity.links.is_empty() || controls.focused.as_ref() == Some(&id);
        if show_requests {
            let focus = controls.push(&id, group.id, true, cx);
            let label = format!("{} waiting", group.activity.waiting);
            line = line.child(
                self.waiting_button(&id, label, &group.activity, p, cx)
                    .track_focus(&focus)
                    .child(tracked(&self.frame, id, in_thread_area)),
            );
        }
        if group.activity.links.is_empty()
            && let Some((stand, label)) = group.activity.urgent()
        {
            line = line.child(
                div()
                    .id(SharedString::from(format!(
                        "project-activity:{}",
                        group.id.unwrap_or("none")
                    )))
                    .role(Role::Label)
                    .aria_label(label.clone())
                    .flex_none()
                    .text_size(px(style::META))
                    .text_color(rgb(stand_color(&stand, p)))
                    .child(label),
            );
        } else if group.activity.links.is_empty() && !expanded && !group.threads.is_empty() {
            let count = group.threads.len();
            let unit = if count == 1 { "thread" } else { "threads" };
            line = line.child(
                div()
                    .id(SharedString::from(format!(
                        "project-count:{}",
                        group.id.unwrap_or("none")
                    )))
                    .role(Role::Label)
                    .aria_label(format!("{count} {unit}"))
                    .flex_none()
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(count.to_string()),
            );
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
            .track_focus(&controls.push(&add, Some(id), true, cx))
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
            let options_id = format!("project-options:{id}");
            let show = {
                let source = options_id.clone();
                let id = id.clone();
                move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    this.open_row_menu(
                        id.clone(),
                        RowKind::Project { source: source.clone() },
                        this.row_corner(&source),
                        w,
                        cx,
                    );
                }
            };
            let activate = show.clone();
            let options = style::icon_button(
                SharedString::from(options_id.clone()),
                "more",
                format!("Project menu for {}", project.name),
                true,
                p,
            )
            .track_focus(&controls.push(&options_id, Some(id), true, cx))
            .aria_description(project.primary.clone())
            .aria_keyshortcuts("Shift+F10")
            .aria_expanded(
                self.thread_menu
                    .as_ref()
                    .is_some_and(|m| matches!(m.kind, RowKind::Project { .. }) && m.id == *id),
            )
            .child(tracked(&self.frame, options_id, in_thread_area))
            .on_click(cx.listener(move |this, _, w, cx| show(this, w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                activate(this, w, cx);
            }));
            line = line.child(plus).child(options);
        }
        let mut panel = div().w_full().flex_none().flex().flex_col().child(line);
        if !expanded && let Some(current) = &group.current {
            panel = panel.child(
                div()
                    .ml(px(20.))
                    .px(px(6.))
                    .py(px(3.))
                    .text_color(rgb(p.muted))
                    .text_size(px(style::SMALL))
                    .text_ellipsis()
                    .child(format!("Current · {current}")),
            );
        }
        if expanded && let Some(project) = group.project {
            let id = &project.id;
            let detail = format!("project-details:{id}");
            let path = display_folder_path(&project.primary, controller.project.browse_home.as_deref());
            let action = ThreadAction::InspectProject(id.clone());
            let enter = action.clone();
            let enabled = ready && controller.state.connected();
            panel = panel.child(
                div()
                    .id(SharedString::from(detail.clone()))
                    .role(Role::Button)
                    .aria_label(format!("Inspect project {}, {}", project.name, project.primary))
                    .aria_disabled(!enabled)
                    .track_focus(&controls.push(&detail, Some(id), true, cx))
                    .tab_index(0)
                    .relative()
                    .ml(px(18.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(rgb(p.muted))
                    .text_size(px(style::SMALL))
                    .when(enabled, |r| {
                        r.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    })
                    .child(div().min_w_0().flex_1().text_ellipsis().child(path))
                    .child(icon("chevron-right", p.muted, 12.).flex_none())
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
        panel
    }

    pub(super) fn thread_rows(
        &mut self,
        controller: &AgentRenderSnapshot,
        in_thread_area: bool,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &controller.state;
        let ready = !state.is_busy() && !controller.project.saving;
        let now = agent::unix_now();
        let query = self.filter_input.read(cx).text().trim().to_string();
        let nav = self.navigation_mut();
        nav.in_thread_area = in_thread_area;
        if nav.query != query {
            nav.search_folded.clear();
            nav.query.clone_from(&query);
            if nav.restore_offset.is_none() {
                nav.sidebar.set_offset(Point::default());
            }
        }
        let mut controls = Controls {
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
                .text_size(px(style::UI))
                .line_height(px(20.))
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
        let reviews = rows::review_activity(state.threads(), &controller.draft_threads);
        for group in groups {
            let mut section = self.project_heading(&group, controller, &mut controls, in_thread_area, p, cx);
            if self.navigation().expanded(group.key()) {
                for draft in group.drafts {
                    let model_name = draft
                        .model
                        .as_deref()
                        .and_then(|model| state.offered_model_label(draft.instance.as_deref(), model));
                    let row = rows::draft_row(draft, state.instances(), model_name);
                    let place = RowPlace {
                        id: &draft.id,
                        project: group.id,
                        draft: true,
                        current: state.thread().is_none() && controller.active_unsent.as_ref() == Some(&draft.id),
                        enabled: ready,
                        folder: draft.project.as_ref().map_or("Home folder", |p| p.primary.as_str()),
                        model: draft.model.as_deref(),
                        effort: draft.effort.as_deref(),
                        state,
                    };
                    section = section.child(self.compact_row(row, place, &mut controls, p, cx));
                }
                for thread in group.threads {
                    let parent = query.is_empty() && state.beside_parent() == Some(thread.thread.as_str());
                    let model_name = thread
                        .model
                        .as_deref()
                        .and_then(|model| state.offered_model_label(thread.instance.as_deref(), model));
                    let row = rows::thread_row(
                        thread,
                        state.instances(),
                        model_name,
                        &controller.project.saved,
                        state.waits_note(&thread.thread),
                        controller.looked_at.as_ref() == Some(&thread.thread),
                        now,
                    )
                    .with_reviews(reviews.get(thread.thread.as_str()), thread.updated, now)
                    .with_draft(controller.draft_threads.contains(&thread.thread));
                    let place = RowPlace {
                        id: &thread.thread,
                        project: group.id,
                        draft: false,
                        current: parent || state.thread() == Some(thread.thread.as_str()),
                        enabled: ready && state.connected(),
                        folder: if thread.cwd.is_empty() {
                            "Home folder"
                        } else {
                            &thread.cwd
                        },
                        model: thread.model.as_deref(),
                        effort: thread.effort.as_deref(),
                        state,
                    };
                    section = section.child(self.compact_row(row, place, &mut controls, p, cx));
                }
            }
            list = list.child(section);
        }
        self.navigation_mut().rows = controls.visible;
        list.into_any_element()
    }

    /// Where a thread's row is, for a menu the keys asked for.
    fn row_corner(&self, thread: &str) -> Point<Pixels> {
        let id = format!("thread:{thread}");
        self.frame
            .borrow()
            .controls
            .iter()
            .find(|(control, _, _)| control == &id || control == thread)
            .map_or_default(|(_, bounds, _)| {
                point(bounds.origin.x + px(24.), bounds.origin.y + bounds.size.height - px(6.))
            })
    }

    /// Brings up the menu of `thread`'s row at `at`.
    pub(crate) fn open_thread_menu(
        &mut self,
        thread: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_row_menu(thread, RowKind::Thread, at, window, cx);
    }

    /// Brings up the menu of an unsent draft row at `at`.
    pub(crate) fn open_draft_menu(
        &mut self,
        draft_id: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_row_menu(draft_id, RowKind::Draft, at, window, cx);
    }

    fn open_row_menu(
        &mut self,
        id: String,
        kind: RowKind,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_rename(true, window, cx);
        if self.picker_open {
            self.close_picker(false, window, cx);
        }
        let within: f32 = window.viewport_size().width.into();
        let (menu_left, _) = place_menu((at.x.into(), 0.), (MENU_WIDTH, 0.), (within, f32::MAX));
        self.thread_menu = Some(ThreadMenu {
            id,
            at,
            row: matches!(kind, RowKind::Project { .. }).then_some(0),
            copy_open: false,
            copy_beside: kind == RowKind::Thread && copy_menu_beside(menu_left, COPY_WIDTH, within).is_some(),
            kind,
            copy_row: None,
        });
        // The surface takes the keys, so the menu's reach it.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn dismiss_row_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ThreadMenu {
            kind: RowKind::Project { source },
            ..
        }) = self.thread_menu.take()
            && let Some(row) = self.navigation().rows.iter().find(|row| row.id == source)
        {
            self.focus_list_row(row, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_thread_menu(&mut self, cx: &mut Context<Self>) {
        if self.thread_menu.take().is_some() {
            cx.notify();
        }
    }

    /// The thread the open menu is of, as the list has it now.
    fn menu_thread(&self, cx: &App) -> Option<agent::types::ThreadSummary> {
        let menu = self.thread_menu.as_ref()?;
        self.model
            .read(cx)
            .agent
            .state()
            .threads()
            .iter()
            .find(|thread| thread.thread == menu.id)
            .cloned()
    }

    /// Carries out an item of the open menu.
    pub(crate) fn take_menu_item(&mut self, item: MenuItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.thread_menu.clone() else {
            return;
        };
        let thread = menu.id;
        let copy = |what| ThreadAction::Copy {
            thread: thread.clone(),
            what,
        };
        let action = match item {
            MenuItem::ProjectSettings => {
                let RowKind::Project { source } = menu.kind else { return };
                self.dismiss_row_menu(window, cx);
                if self.model.read(cx).agent.project().saved.iter().any(|p| p.id == thread) {
                    self.action(
                        ThreadAction::OpenSettings {
                            page: Some(crowbar_protocol::lever::project_settings_page(&thread)),
                        },
                        window,
                        cx,
                    );
                    self.navigation_mut().settings_return = Some(source);
                }
                return;
            }
            MenuItem::Copy => {
                if let Some(menu) = self.thread_menu.as_mut() {
                    menu.copy_open = copy_open_after_press(menu.copy_beside, menu.copy_open);
                    menu.copy_row = None;
                }
                cx.notify();
                return;
            }
            MenuItem::Rename => {
                self.thread_menu = None;
                self.start_rename(thread, window, cx);
                return;
            }
            MenuItem::RegenerateTitle => ThreadAction::RegenerateTitle(thread.clone()),
            MenuItem::MarkUnread => ThreadAction::MarkUnread(thread.clone()),
            MenuItem::CopyPath => copy(CopyWhat::Path),
            MenuItem::CopyThread => copy(CopyWhat::Thread),
            MenuItem::CopyId => copy(CopyWhat::Id),
            MenuItem::Archive => ThreadAction::ArchiveThread(thread.clone()),
            MenuItem::Delete => ThreadAction::AskDeleteThread(thread.clone()),
            MenuItem::DiscardDraft => ThreadAction::DiscardDraft(thread.clone()),
        };
        log::info!("SHELL agent-thread-menu item={}", item.id());
        self.thread_menu = None;
        self.action(action, window, cx);
        cx.notify();
    }

    /// A key while the menu is up. Says whether the menu took it.
    pub(crate) fn thread_menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.thread_menu.as_ref() else {
            return false;
        };
        let (entries, copies): (Vec<MenuEntry>, Vec<MenuEntry>) = if matches!(menu.kind, RowKind::Project { .. }) {
            (rows::project_menu().into_iter().flatten().collect(), Vec::new())
        } else if menu.kind == RowKind::Draft {
            (rows::draft_menu().into_iter().flatten().collect(), Vec::new())
        } else {
            let Some(thread) = self.menu_thread(cx) else {
                self.close_thread_menu(cx);
                return false;
            };
            let connected = self.model.read(cx).agent.state().connected();
            (
                rows::thread_menu(&thread, connected).into_iter().flatten().collect(),
                rows::copy_menu(&thread, connected),
            )
        };
        let Some(menu) = self.thread_menu.as_mut() else {
            return false;
        };
        let on_copy = menu
            .row
            .and_then(|row| entries.get(row))
            .is_some_and(|entry| entry.item == MenuItem::Copy);
        match key {
            "escape" | "left" if menu.copy_open => {
                menu.copy_open = false;
                menu.copy_row = None;
            }
            "escape" => self.dismiss_row_menu(window, cx),
            "up" | "down" if menu.copy_open => menu.copy_row = step_row(&copies, menu.copy_row, key == "down"),
            "up" | "down" => menu.row = step_row(&entries, menu.row, key == "down"),
            "right" if on_copy => {
                menu.copy_open = true;
                menu.copy_row = step_row(&copies, None, true);
            }
            "enter" | "space" => {
                let item = if menu.copy_open {
                    menu.copy_row.and_then(|row| copies.get(row))
                } else {
                    menu.row.and_then(|row| entries.get(row))
                };
                if let Some(entry) = item.filter(|entry| entry.enabled) {
                    let item = entry.item;
                    self.take_menu_item(item, window, cx);
                    if item == MenuItem::Copy
                        && let Some(menu) = self.thread_menu.as_mut()
                    {
                        menu.copy_row = step_row(&copies, None, true);
                    }
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn menu_item(&self, entry: &MenuEntry, on: bool, opens: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let item = entry.item;
        let enabled = entry.enabled;
        let ink = match (enabled, entry.danger) {
            (false, _) => style::mix(p.muted, p.elevated(), 0.45),
            (true, true) => p.danger(),
            (true, false) => p.text,
        };
        let fill = style::mix(p.elevated(), p.text, if p.is_dark() { 0.10 } else { 0.07 });
        div()
            .id(SharedString::from(format!("thread-menu-{}", item.id())))
            .role(Role::MenuItem)
            .aria_label(entry.label)
            .relative()
            .w_full()
            .h(px(MENU_ITEM))
            .px(px(10.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(style::UI))
            .text_color(rgb(ink))
            .when(on && enabled, |d| d.bg(rgb(fill)))
            .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(rgb(fill))))
            .child(div().flex_1().min_w_0().text_ellipsis().child(entry.label))
            .when(opens, |d| d.child(icon("chevron-right", p.muted, 14.)))
            .child(tracked(&self.frame, format!("thread-menu:{}", item.id()), false))
            // Stop propagation so mousedown on a menu item does not trigger the backdrop close handler.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(opens, |d| {
                d.on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if *hovered
                        && let Some(menu) = this.thread_menu.as_mut()
                        && menu.copy_beside
                        && !menu.copy_open
                    {
                        menu.copy_open = true;
                        menu.copy_row = None;
                        cx.notify();
                    }
                }))
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.take_menu_item(item, w, cx);
                }
            }))
    }

    fn menu_panel(&self, id: &'static str, label: &'static str, width: f32, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Menu)
            .aria_label(label)
            .absolute()
            .w(px(width))
            .p(px(MENU_PAD))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
    }

    /// The open menu, over everything else the surface draws. A press
    /// anywhere off it puts it away.
    pub(super) fn thread_menu_layer(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let menu = self.thread_menu.as_ref()?;
        let state = &controller.state;
        let project = matches!(menu.kind, RowKind::Project { .. });
        let (groups, copies) = if project {
            if !controller.project.saved.iter().any(|p| p.id == menu.id) {
                return None;
            }
            (rows::project_menu(), Vec::new())
        } else if menu.kind == RowKind::Draft {
            if !controller.unsent_threads.iter().any(|d| d.id == menu.id) {
                return None;
            }
            (rows::draft_menu(), Vec::new())
        } else {
            let thread = state.threads().iter().find(|thread| thread.thread == menu.id)?;
            (
                rows::thread_menu(thread, state.connected()),
                rows::copy_menu(thread, state.connected()),
            )
        };
        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let (left, top) = place_menu(
            (menu.at.x.into(), menu.at.y.into()),
            (MENU_WIDTH, menu_height(&groups)),
            within,
        );

        let mut panel = self
            .menu_panel("thread-menu", if project { "Project" } else { "Thread" }, MENU_WIDTH, p)
            .left(px(left))
            .top(px(top));
        let mut index = 0;
        let mut copy_row_top = top;
        for (group_ix, group) in groups.iter().enumerate() {
            if group_ix > 0 {
                panel = panel.child(div().flex_none().h(px(MENU_GROUP_GAP)));
            }
            for entry in group {
                let opens = entry.item == MenuItem::Copy;
                if opens {
                    copy_row_top = top + MENU_PAD + index as f32 * MENU_ITEM + group_ix as f32 * MENU_GROUP_GAP;
                }
                let on = menu.row == Some(index) || (opens && menu.copy_open);
                panel = panel.child(self.menu_item(entry, on, opens, p, cx));
                index += 1;
            }
        }

        let copy_panel = menu.copy_open.then(|| {
            let size = (COPY_WIDTH, 2. * MENU_PAD + copies.len() as f32 * MENU_ITEM);
            let (x, y) = place_copy_menu((left, top), copy_row_top, size, within);
            let mut copy_panel = self
                .menu_panel("thread-copy-menu", "Copy", COPY_WIDTH, p)
                .left(px(x))
                .top(px(y));
            for (ix, entry) in copies.iter().enumerate() {
                copy_panel = copy_panel.child(self.menu_item(entry, menu.copy_row == Some(ix), false, p, cx));
            }
            copy_panel
        });

        Some(
            deferred(
                div()
                    .id("thread-menu-layer")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.dismiss_row_menu(w, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, w, cx| this.dismiss_row_menu(w, cx)),
                    )
                    .child(panel)
                    .children(copy_panel),
            )
            .with_priority(2),
        )
    }

    pub(super) fn rename_composing(&self, cx: &App) -> bool {
        self.rename_input.read(cx).is_composing()
    }

    pub(super) fn rename_overlay(&self, window: &Window, cx: &App) -> Option<Deferred> {
        self.renaming.as_ref()?;
        crowbar_ui::TextInput::editing_overlay(&self.rename_input, window, cx)
    }

    /// Turns `thread`'s title into a field, with all of it selected.
    pub(crate) fn start_rename(&mut self, thread: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = self
            .model
            .read(cx)
            .agent
            .state()
            .threads()
            .iter()
            .find(|t| t.thread == thread)
            .map(|t| t.title.clone());
        let Some(title) = title else {
            return;
        };
        // Refuse opening rename while Lever is disconnected so edits are not silently dropped.
        if !self.model.read(cx).agent.state().connected() {
            return;
        }
        self.finish_rename(true, window, cx);
        let all = 0..title.len();
        self.rename_was.clone_from(&title);
        self.rename_input.update(cx, |input, cx| {
            input.set_text_selected(title, all, cx);
            input.begin_writing(cx);
        });
        self.renaming = Some(thread);
        let field = self.rename_input.focus_handle(cx);
        if self.rename_blur.is_none() {
            self.rename_blur = Some(cx.on_blur(&field, window, |this, window, cx| {
                this.finish_rename(true, window, cx);
            }));
        }
        window.focus(&field, cx);
        cx.notify();
    }

    /// Ends the naming of a thread: with the title typed, or as it was.
    pub(crate) fn finish_rename(&mut self, take: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.renaming.take() else {
            return;
        };
        if self.rename_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let title = self.rename_input.update(cx, |input, cx| {
            input.end_writing(cx);
            input.take_text(cx)
        });
        // Skip unchanged input so closing the field cannot overwrite a title updated while open.
        if take && title_was_typed(&self.rename_was, &title) {
            self.dispatch_intent(AgentIntent::Action(ThreadAction::Rename { thread, title }), window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    // Named one by one: GPUI's own `test` would stand in for Rust's.
    use super::{
        COPY_WIDTH, Dimmed, HarnessMark, MENU_EDGE, MenuEntry, MenuItem, copy_menu_beside, copy_open_after_press,
        harness_tip, place_copy_menu, place_menu, step_row, title_was_typed,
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
        let size = (COPY_WIDTH, 102.);
        assert_eq!(place_copy_menu((100., 200.), 305., size, (900., 800.)), (312., 299.));
        assert_eq!(place_copy_menu((676., 200.), 305., size, (900., 800.)), (512., 299.));
        let (x, y) = place_copy_menu((100., 200.), 305., size, (420., 800.));
        assert_eq!((x, y), (124., 335.));
        assert!(x + COPY_WIDTH + MENU_EDGE <= 420.);
        // Hover only opens beside the menu; overlapping it would cover Archive and Delete.
        assert_eq!(copy_menu_beside(100., COPY_WIDTH, 900.), Some(312.));
        assert_eq!(copy_menu_beside(676., COPY_WIDTH, 900.), Some(512.));
        assert_eq!(copy_menu_beside(100., COPY_WIDTH, 420.), None);
        assert!(copy_open_after_press(true, true));
        assert!(copy_open_after_press(true, false));
        assert!(copy_open_after_press(false, false));
        assert!(!copy_open_after_press(false, true));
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
