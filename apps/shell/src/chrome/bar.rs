// SPDX-License-Identifier: MIT
mod layout;
mod menu;

use std::fmt::Write as _;

use crowbar_ui::Icon;
use gpui::{prelude::*, *};
use layout::{APP, CHIP, Face, Group, Layout, SHIELD, THREAD, TOOL};

use crate::{
    agent, agent_workspaces, appearance, calendar, compositor,
    drawer::{self, activity_mark, bar_mark_asset, render_mark_stop, render_root_sign},
    launcher,
    model::Model,
    quick_settings,
    quick_timer::{Phase, QuickTimer},
    theme::Palette,
    ui::{bar_strip, display_palette, icon},
    yolo,
};

const CONTROL: f32 = 20.;
const CLOCK_EMS: f32 = 3.4;
const CLOCK_WITH_PERIOD_EMS: f32 = 5.2;
const TIMER_EMS: f32 = 3.2;

pub(crate) use layout::{MarkRoom, recording_width};

/// The space a bar keeps for the recording mark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Slot {
    pub(crate) left: f32,
    pub(crate) width: f32,
    pub(crate) height: Pixels,
    pub(crate) room: MarkRoom,
}

/// Whether a numbered workspace has visible windows, only minimized windows, or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceOccupancy {
    Empty,
    AllMinimized,
    Visible,
}

pub(crate) fn workspace_occupancy(clients: &[compositor::Client], id: i32) -> WorkspaceOccupancy {
    let mut has_any = false;
    for client in clients {
        if client.workspace.id == id {
            if !client.minimized {
                return WorkspaceOccupancy::Visible;
            }
            has_any = true;
        }
    }
    if has_any {
        WorkspaceOccupancy::AllMinimized
    } else {
        WorkspaceOccupancy::Empty
    }
}

pub(crate) fn bar_workspaces(active: i32, clients: &[compositor::Client]) -> Vec<i32> {
    let mut workspaces = vec![1, 2, 3, 4];
    for id in std::iter::once(active).chain(clients.iter().map(|c| c.workspace.id)) {
        if id > 4 && !workspaces.contains(&id) {
            workspaces.push(id);
        }
    }
    workspaces.sort_unstable();
    workspaces
}

pub(crate) struct Bar {
    pub(crate) model: Entity<Model>,
}

#[derive(Clone, Copy)]
struct Workspace {
    id: i32,
    occupancy: WorkspaceOccupancy,
    attention: bool,
    selected: bool,
}

impl Workspace {
    fn from_model(m: &Model, id: i32) -> Self {
        Self {
            id,
            occupancy: workspace_occupancy(&m.snapshot.clients, id),
            attention: m.snapshot.clients.iter().any(|c| c.workspace.id == id && c.attention),
            selected: agent_workspaces::numbered_chip_selected(&m.snapshot, id),
        }
    }

    fn label(self) -> String {
        let state = match self.occupancy {
            WorkspaceOccupancy::Empty => "",
            WorkspaceOccupancy::Visible => ", occupied",
            WorkspaceOccupancy::AllMinimized => ", all minimized",
        };
        let attention = if self.attention { ", needs attention" } else { "" };
        format!("Workspace {}{state}{attention}", self.id)
    }

    fn cue(self, p: Palette) -> Div {
        let ink = if self.selected { p.on_accent } else { p.muted };
        let accent = if self.selected { p.on_accent } else { p.accent };
        let ring = self.occupancy == WorkspaceOccupancy::AllMinimized;
        let dot = self.occupancy == WorkspaceOccupancy::Visible && !self.selected && !self.attention;
        let line = || {
            div()
                .flex_none()
                .w(px(if ring { 4. } else { 11. }))
                .h(px(2.))
                .rounded_full()
                .bg(rgb(accent))
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(1.))
            .h(px(3.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(1.))
            .when(self.attention, |d| d.child(line()))
            .when(ring || dot, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(3.))
                        .rounded_full()
                        .when(ring, |d| d.border_1().border_color(rgb(ink)))
                        .when(dot, |d| d.bg(rgb(ink))),
                )
            })
            .when(self.attention && ring, |d| d.child(line()))
    }

    fn chip(self, p: Palette, role: Role) -> Stateful<Div> {
        let selected = self.selected;
        let ink = if selected {
            p.on_accent
        } else if self.occupancy == WorkspaceOccupancy::Visible {
            p.text
        } else {
            p.muted
        };
        div()
            .id(("workspace", self.id as usize))
            .role(role)
            .aria_label(self.label())
            .when_else(
                role == Role::Tab,
                |d| d.aria_selected(selected),
                |d| d.aria_toggled(if selected { Toggled::True } else { Toggled::False }),
            )
            .flex_none()
            .relative()
            .w(p.grow(CHIP))
            .h(p.grow(19.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(p.interface.px(11.))
            .line_height(p.interface.line(14.))
            .text_color(rgb(ink))
            .when(selected, |d| d.bg(rgb(p.accent)).font_weight(p.interface.emphasis()))
            .when(!selected, |d| d.hover(move |s| s.bg(rgb(p.surface))))
            .child(div().pb(px(2.)).child(self.id.to_string()))
            .child(self.cue(p))
    }
}

struct Workspaces {
    numbered: Vec<Workspace>,
    threads: Vec<agent_workspaces::AgentChip>,
}

impl Workspaces {
    fn read(m: &Model) -> Self {
        Self {
            numbered: bar_workspaces(m.snapshot.workspace, &m.snapshot.clients)
                .into_iter()
                .map(|id| Workspace::from_model(m, id))
                .collect(),
            threads: agent_workspaces::agent_chips(
                &m.snapshot,
                m.agent.state().threads(),
                m.agent.state().active_uses(),
            ),
        }
    }

    fn layout(&self, m: &Model, width: f32) -> Layout {
        let timer = m.popover::<calendar::CalendarPopover>().is_none() && m.timer.phase != Phase::Ready;
        Layout::fit(m, width, self.numbered.len(), self.threads.len(), timer)
    }

    fn inline(self, model: &Entity<Model>, p: Palette, space: f32, cx: &App) -> Stateful<Div> {
        let m = model.read(cx);
        let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(m.palette()).into()));
        let compositor = m.compositor.clone();
        let thread_controls = self.threads.into_iter().map(|chip| {
            let show = m.compositor.clone();
            let model = model.clone();
            let thread = chip.thread.clone();
            let menu_thread = thread.clone();
            let title: SharedString = chip.title.into();
            div()
                .id(format!("agent-workspace-{}", chip.thread))
                .role(Role::Tab)
                .aria_label(format!(
                    "Agent workspace, {title}{}",
                    if chip.using { ", in use" } else { "" }
                ))
                .aria_selected(chip.visiting)
                .relative()
                .w(px(THREAD))
                .h(p.grow(19.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .when(chip.visiting, |d| d.bg(rgb(p.accent)))
                .when(!chip.visiting, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                .child(img(mark.clone()).size(px(11.)).object_fit(ObjectFit::Contain))
                .when(chip.using && !chip.visiting, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(1.))
                            .top(px(1.))
                            .size(px(4.))
                            .rounded_full()
                            .bg(rgb(p.accent)),
                    )
                })
                .tooltip(move |_, cx| {
                    cx.new(|_| agent_workspaces::ChipTip {
                        label: title.clone(),
                        palette: p,
                    })
                    .into()
                })
                .on_click(move |_, _, _| show.show_agent_workspace(thread.clone()))
                .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                    agent_workspaces::toggle_menu(model.clone(), menu_thread.clone(), f32::from(event.position.x), cx);
                })
        });
        div()
            .id("workspaces")
            .role(Role::TabList)
            .aria_label("Workspaces")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .children(self.numbered.into_iter().map(|ws| {
                let compositor = compositor.clone();
                ws.chip(p, Role::Tab)
                    .on_click(move |_, _, _| compositor.focus_workspace(ws.id))
            }))
            .when(thread_controls.len() > 0, |d| {
                d.child(div().flex().gap(px(2.)).ml(px(space - 2.)).children(thread_controls))
            })
    }
}

fn timer_ink(p: Palette) -> u32 {
    [p.accent, p.focus]
        .into_iter()
        .find(|&ink| {
            [p.canvas, p.surface, p.surface_elevated]
                .into_iter()
                .all(|bg| crowbar_theme::contrast_ratio(ink, bg) >= 4.5)
        })
        .unwrap_or(p.text)
}

fn timer_button(timer: QuickTimer, fit: Layout, p: Palette) -> Option<Stateful<Div>> {
    let compact = fit.timer <= 48.;
    let (label, value, icon) = match timer.phase {
        Phase::Ready => return None,
        Phase::Running(_) => ("Timer running", timer.formatted(), Icon::Clock),
        Phase::Paused => ("Timer paused", timer.formatted(), Icon::Pause),
        Phase::Finished => (
            "Timer complete",
            if compact { "Done" } else { "Timer done" }.to_owned(),
            Icon::Check,
        ),
    };
    let finished = timer.phase == Phase::Finished;
    let paused = timer.phase == Phase::Paused;
    let face = if finished { p.interface } else { p.mono };
    let color = timer_ink(p);
    let name = if finished {
        label.to_owned()
    } else {
        format!("{label}, {value}")
    };
    let button = div()
        .id("bar-timer")
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(p.grow(if fit.timer == 0. { 11. } else { 19. }))
        .gap(px(4.))
        .font(face.font())
        .when_else(
            compact,
            |d| {
                let slot = if fit.timer == 0. { fit.clock } else { fit.timer };
                let symbol = if paused && fit.timer > 0. { 10. } else { 0. };
                d.w(px(slot))
                    .text_size(face.px(10.).min(px((slot - symbol) / TIMER_EMS)))
            },
            |d| d.text_size(face.px(11.5)),
        )
        .when(!compact, |d| d.px(px(5.)))
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(rgb(color))
        .font_weight(face.emphasis())
        .when(finished || paused && fit.timer == 0., |d| d.bg(rgb(p.surface)))
        .hover(move |s| s.bg(rgb(p.surface_elevated)))
        .when(!compact || paused && fit.timer > 0., |d| {
            d.child(
                div()
                    .flex()
                    .justify_center()
                    .w(px(if compact { 6. } else { 13. }))
                    .child(
                        p.icon(icon, color, 13.)
                            .flex_none()
                            .debug_selector(move || format!("Timer icon: {}", icon.name())),
                    ),
            )
        })
        .child(div().whitespace_nowrap().child(value));
    Some(button)
}

fn button(
    id: &'static str,
    name: &'static str,
    width: f32,
    surface: u32,
    opened: Option<bool>,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .when_some(opened, |d, open| {
            d.aria_expanded(open).when(open, |d| d.bg(rgb(surface)))
        })
        .flex_none()
        .w(px(width))
        .h(p.grow(CONTROL))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(surface)))
}

fn agent_button(m: &Model, fit: Layout, p: Palette) -> Stateful<Div> {
    let quotes = m.agent.total_staged_quotes();
    let open = m.agent_window.is_some();
    let staged = quotes > 0 && !open;
    let waiting = m.agent.state().mark() == agent::Mark::Waiting && !open;
    let color = if staged {
        p.on_accent
    } else if waiting {
        p.accent
    } else {
        p.muted
    };
    button(
        "agent-summon",
        "Agent",
        fit.agent,
        if staged { p.accent } else { p.surface },
        Some(open),
        p,
    )
    .gap(px(4.))
    .when(waiting, |d| d.bg(rgb(p.surface)))
    .when(staged, |d| d.bg(rgb(p.accent)))
    .child(icon("robot", color, 15.))
    .when(staged, |d| {
        d.aria_label(format!("Agent, {quotes} quotes ready")).child(
            div()
                .text_size(p.interface.px(10.5))
                .font_weight(p.interface.emphasis())
                .text_color(rgb(p.on_accent))
                .child(if quotes > 99 {
                    "99+".to_string()
                } else {
                    quotes.to_string()
                }),
        )
    })
}

fn updates_ready(ready: u32) -> String {
    format!("Updates, {ready} ready")
}

fn updates_button(ready: u32, p: Palette) -> Stateful<Div> {
    let tip: SharedString = match ready {
        1 => "1 update ready".into(),
        _ => format!("{ready} updates ready").into(),
    };
    button("updates", "Updates", TOOL, p.surface, None, p)
        .aria_label(updates_ready(ready))
        .child(p.icon(Icon::Refresh, p.muted, 13.5))
        .tooltip(move |_, cx| {
            let label = tip.clone();
            cx.new(|_| agent_workspaces::ChipTip { label, palette: p }).into()
        })
}

fn open_updates(m: &Model) {
    m.launcher_client.launch_updates(m.compositor.clone(), m.tx.carrying());
}

fn status(item: Stateful<Div>, width: f32, compact: bool, p: Palette) -> Stateful<Div> {
    item.flex_none()
        .w(px(width))
        .justify_center()
        .whitespace_nowrap()
        .when(compact, |d| d.px(px(1.)).gap(px(2.)).text_size(p.interface.px(10.)))
}

impl Bar {
    pub(crate) fn shield_center(m: &Model, width: Pixels) -> Pixels {
        let fit = Workspaces::read(m).layout(m, f32::from(width));
        px(fit.pad + fit.left - SHIELD / 2.)
    }

    /// Where a bar `width` wide keeps the space for the recording mark, if it has the room.
    pub(crate) fn recording_slot(m: &Model, width: Pixels) -> Option<Slot> {
        let fit = Workspaces::read(m).layout(m, f32::from(width));
        let p = display_palette(m.palette(), width.into());
        (fit.record > 0.).then(|| Slot {
            left: fit.mark_left(),
            width: fit.record,
            height: p.grow(f32::from(m.surface_style().bar_height)),
            room: fit.mark_room,
        })
    }

    fn tools(
        &self,
        fit: Layout,
        bar_w: f32,
        p: Palette,
        after: Option<Stateful<Div>>,
        pill: Option<Stateful<Div>>,
        cx: &Context<Self>,
    ) -> Div {
        let m = self.model.read(cx);
        let state = m.agent.state();
        let track = || (m.mark_overlay.is_none()).then(|| (m.agent_view.clone(), 0., 0.));
        let sign = state.root_sign().filter(|s| *s != agent::RootSign::Yolo);
        let quick = m.popover::<quick_settings::QuickSettingsPopover>().is_some();
        let themes = m.popover::<appearance::switcher::ThemeSwitcher>().is_some();
        let lock = m.compositor.clone();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(fit.tools_gap))
            .when(fit.record > 0., |d| {
                d.child(
                    div()
                        .debug_selector(|| "Recording space".into())
                        .flex_none()
                        .w(px(fit.record))
                        .h(p.grow(CONTROL))
                        .when(after.is_none(), Styled::mr_auto),
                )
            })
            .when_some(after, |d, timer| d.child(timer.mr_auto()))
            .when_some(sign, |d, sign| {
                d.child(
                    status(render_root_sign(sign, p, track()), fit.root, fit.compact_status, p)
                        .role(Role::Status)
                        .aria_label("Root allowance"),
                )
            })
            .when_some(pill, |d, pill| {
                d.child(pill).when(state.mark_shows_stop(), |d| {
                    d.child(
                        status(render_mark_stop(p, track()), fit.stop, fit.compact_status, p)
                            .on_click(cx.listener(|this, _, _, cx| drawer::stop_all_from_mark(&this.model, cx))),
                    )
                })
            })
            .when(fit.updates, |d| {
                d.child(
                    updates_button(m.updates_ready, p)
                        .on_click(cx.listener(|this, _, _, cx| open_updates(this.model.read(cx)))),
                )
            })
            .when(fit.group != Group::All, |d| {
                d.child(
                    agent_button(m, fit, p).on_click(cx.listener(move |this, _, window, cx| {
                        drawer::toggle_from_bar(&this.model, bar_w, window.display(cx).map(|d| d.id()), cx);
                    })),
                )
            })
            .when(matches!(fit.group, Group::None | Group::Workspaces), |d| {
                d.child(
                    button("theme-switcher", "Quick Themes", APP, p.surface, Some(themes), p)
                        .child(p.icon(Icon::Palette, p.muted, 15.))
                        .on_click(
                            cx.listener(|this, _, _, cx| appearance::toggle_theme_switcher(this.model.clone(), cx)),
                        ),
                )
                .child(
                    button("lock", "Lock", TOOL, p.surface, None, p)
                        .child(p.icon(Icon::Lock, p.muted, 13.5))
                        .on_click(move |_, _, _| lock.lock(true)),
                )
            })
            .when(fit.group != Group::All, |d| {
                d.child(
                    button("quick-settings", "Quick Settings", TOOL, p.surface, Some(quick), p)
                        .child(p.icon(Icon::Settings, if quick { p.accent } else { p.muted }, 13.5))
                        .on_click(cx.listener(|this, _, _, cx| quick_settings::toggle(this.model.clone(), cx))),
                )
            })
    }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let p = display_palette(self.model.read(cx).palette(), width);
        let strip = size(px(width), px(bar_strip(p, width)));
        let fit = {
            let m = self.model.read(cx);
            Workspaces::read(m).layout(m, width)
        };
        let fit_mark = |pill| status(pill, fit.mark, fit.compact_status, p);
        let (pill, preview) = activity_mark(&self.model, strip, true, fit_mark, window, cx);
        let m = self.model.read(cx);
        let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(m.palette()).into()));
        let workspaces = Workspaces::read(m);
        let title = if m.snapshot.connected {
            m.snapshot.active.title.clone()
        } else {
            "Connecting to the compositor…".into()
        };
        let calendar = m.popover::<calendar::CalendarPopover>().is_some();
        let style = m.surface_style();
        let timer = if calendar { None } else { timer_button(m.timer, fit, p) }
            .map(|t| t.on_click(cx.listener(|this, _, _, cx| calendar::toggle(this.model.clone(), cx))));
        let (before, after, below) = if fit.timer == 0. {
            (None, None, timer)
        } else if fit.timer_left {
            (timer, None, None)
        } else {
            (None, timer, None)
        };
        let stacked = below.is_some();
        let designed = f32::from(style.bar_height);
        let height = p.grow(designed);
        let half = p.grow((designed / 2.).min(11.));
        let applications = m
            .popover::<launcher::Launcher>()
            .and_then(|open| open.read(cx).ok())
            .is_some_and(launcher::Launcher::shows_applications);
        let yolo_open = m.popover::<yolo::YoloPopover>().is_some();
        let shield = yolo::switch(m.agent.state().yolo_mode(), yolo_open, p)
            .on_click(cx.listener(|this, _, _, cx| yolo::press_switch(this.model.clone(), Self::shield_center, cx)));
        let strip = if fit.group == Group::None {
            workspaces.inline(&self.model, p, fit.space, cx)
        } else {
            let active = m.snapshot.workspace;
            let visiting = workspaces.threads.iter().find(|c| c.visiting);
            let current = Workspace::from_model(m, active);
            let mut label = if let Some(thread) = visiting {
                format!("Agent workspace, {}", thread.title)
            } else {
                current.label()
            };
            for ws in &workspaces.numbered {
                if ws.attention && !ws.selected {
                    let _ = write!(label, ", Workspace {} needs attention", ws.id);
                }
            }
            let elsewhere = workspaces.numbered.iter().any(|ws| ws.attention && !ws.selected);
            let using = workspaces.threads.iter().any(|c| c.using);
            if using {
                label.push_str(", Agent using a window");
            }
            let open = m.popover::<menu::Menu>().is_some();
            button("workspace-menu-button", "Workspaces", fit.menu, p.accent, Some(open), p)
                .aria_label(format!("Workspaces, {label}"))
                .relative()
                .gap(px(2.))
                .text_color(rgb(p.on_accent))
                .bg(rgb(p.accent))
                .font_weight(p.interface.emphasis())
                .when_else(
                    visiting.is_some(),
                    |d| d.child(img(mark.clone()).size(px(11.))),
                    |d| {
                        d.child(
                            div()
                                .relative()
                                .h(p.grow(CONTROL))
                                .flex()
                                .items_center()
                                .child(div().pb(px(2.)).child(active.to_string()))
                                .child(current.cue(p)),
                        )
                    },
                )
                .child(p.icon(Icon::ChevronDown, p.on_accent, 10.))
                .when(using || elsewhere, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .size(px(4.))
                            .rounded_full()
                            .bg(rgb(p.on_accent)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| menu::toggle(this.model.clone(), cx)))
        };
        let digits = m.lock_time.split(' ').next().unwrap_or_default();
        let time = match fit.face {
            Face::Dated => m.clock.clone(),
            Face::Time => m.lock_time.clone(),
            Face::Digits => digits.to_owned(),
        };
        let ems = if time.len() > digits.len() {
            CLOCK_WITH_PERIOD_EMS
        } else {
            CLOCK_EMS
        };
        div()
            .debug_selector(|| "Desktop bar surface".to_string())
            .w_full()
            .h(height)
            .flex()
            .items_center()
            .px(px(fit.pad))
            .gap(px(fit.gap))
            .font(p.interface.font())
            .text_size(p.interface.px(11.5))
            .line_height(p.interface.line(15.))
            .text_color(rgb(p.text))
            .bg(rgb(p.canvas))
            .when(designed > 20. && (!stacked || designed > 22.), |d| {
                d.border_b(px(f32::from(style.frame_border))).border_color(rgb(
                    if p.contrast == crowbar_theme::accessibility::ContrastMode::High {
                        p.line
                    } else {
                        crowbar_theme::mix(p.canvas, p.text, 0.16)
                    },
                ))
            })
            .child(
                div()
                    .flex_none()
                    .w(px(fit.left))
                    .flex()
                    .items_center()
                    .gap(px(fit.space))
                    .when(fit.group != Group::All, |d| {
                        d.child(
                            button("applications", "Applications", APP, p.surface, Some(applications), p)
                                .child(img(mark).size(px(15.)).object_fit(ObjectFit::Contain))
                                .on_click(
                                    cx.listener(|this, _, _, cx| launcher::toggle_applications(this.model.clone(), cx)),
                                ),
                        )
                    })
                    .child(strip)
                    .when(fit.title && !title.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(p.muted))
                                .child(title),
                        )
                    })
                    .when_some(before, |d, t| d.child(t.ml_auto()))
                    .child(shield.ml_auto()),
            )
            .child(
                div()
                    .w(px(fit.clock))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        button("clock", "Calendar", fit.clock, p.surface, Some(calendar), p)
                            .aria_label(format!("Calendar, {}", m.clock))
                            .font_weight(p.interface.emphasis())
                            .whitespace_nowrap()
                            .when(fit.face != Face::Dated, |d| {
                                d.text_size(p.interface.px(11.5).min(px(fit.clock / ems)))
                            })
                            .when(stacked, |d| {
                                d.h(half)
                                    .line_height(half)
                                    .text_size(p.interface.px(10.).min(px(fit.clock / ems)))
                            })
                            .child(div().debug_selector(|| "Bar time".into()).flex_none().child(time))
                            .on_click(cx.listener(|this, _, _, cx| calendar::toggle(this.model.clone(), cx))),
                    )
                    .when_some(below, |d, t| d.child(t.h(half).line_height(half))),
            )
            .child(self.tools(fit, width, p, after, pill, cx))
            .children(preview)
    }
}

#[cfg(test)]
mod tests;
