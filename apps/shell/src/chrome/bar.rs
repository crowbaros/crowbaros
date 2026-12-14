// SPDX-License-Identifier: MIT
use gpui::{prelude::*, *};

use crate::{
    agent, agent_workspaces, appearance, calendar, compositor,
    drawer::{self, bar_mark_asset, render_mark_pill, render_mark_stop, render_root_sign},
    launcher,
    model::Model,
    quick_settings,
    quick_timer::{Phase, QuickTimer},
    theme::Palette,
    ui::icon,
    yolo,
};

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

fn timer_button(timer: QuickTimer, p: Palette) -> Option<Stateful<Div>> {
    let (label, value) = match timer.phase {
        Phase::Ready => return None,
        Phase::Running(_) => ("Timer running", timer.formatted()),
        Phase::Paused => ("Timer paused", timer.formatted()),
        Phase::Finished => ("Timer complete", "Timer done".to_owned()),
    };
    let finished = timer.phase == Phase::Finished;
    let color = crowbar_ui::compact::signal(p.ui);
    let name = if finished {
        label.to_owned()
    } else {
        format!("{label}, {value}")
    };
    let button = div()
        .id("bar-timer")
        .role(Role::Button)
        .aria_label(name)
        .flex()
        .items_center()
        .h(px(19.))
        .gap(px(4.))
        .px(px(5.))
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(rgb(color))
        .font_weight(FontWeight::SEMIBOLD)
        .when(finished, |d| d.bg(rgba((color << 8) | 0x18)))
        .hover(move |s| s.bg(rgba((color << 8) | 0x25)))
        .when(timer.phase == Phase::Paused, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(13.))
                    .gap(px(2.))
                    .children((0..2).map(|_| div().w(px(2.)).h(px(9.)).rounded(px(1.)).bg(rgb(color)))),
            )
        })
        .when(timer.phase != Phase::Paused, |d| {
            d.child(icon(if finished { "check" } else { "clock" }, color, 13.))
        })
        .child(
            div()
                .whitespace_nowrap()
                .when(!finished, |d| d.font_family(crowbar_ui::FONT_MONO))
                .child(value),
        );
    Some(button)
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let bar_w: f32 = window.viewport_size().width.into();
        if bar_w > 0.
            && let Ok(mut view) = m.agent_view.lock()
        {
            view.bar_width = bar_w;
        }
        let p = m.palette();
        let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(&m.preferences).into()));
        let active = m.snapshot.workspace;
        let title = if m.snapshot.connected {
            m.snapshot.active.title.clone()
        } else {
            "Connecting to the compositor…".into()
        };
        let clock = m.clock.clone();
        let wanting: Vec<i32> = m
            .snapshot
            .clients
            .iter()
            .filter(|c| c.attention)
            .map(|c| c.workspace.id)
            .collect();
        let workspaces = bar_workspaces(active, &m.snapshot.clients);
        let agent_chips =
            agent_workspaces::agent_chips(&m.snapshot, m.agent.state().threads(), m.agent.state().active_uses());
        let chip_mark = mark.clone();
        let calendar_open = m.popover::<calendar::CalendarPopover>().is_some();
        let timer = if calendar_open { None } else { timer_button(m.timer, p) }.map(|button| {
            button
                .flex_none()
                .on_click(cx.listener(|this, _, _, cx| calendar::toggle(this.model.clone(), cx)))
        });
        let compact = timer.is_some() && (bar_w < 800. || (bar_w < 940. && m.agent.state().mark_shows_stop()));
        let (before, after) = if compact { (timer, None) } else { (None, timer) };
        let quick_settings_open = m.popover::<quick_settings::QuickSettingsPopover>().is_some();
        let yolo_on = m.agent.state().yolo_mode();
        let yolo_open = m.popover::<yolo::YoloPopover>().is_some();
        let compositor = m.compositor.clone();
        let lock_compositor = compositor.clone();
        div()
            .size_full()
            .flex()
            .items_center()
            .px(px(10.))
            .gap(px(12.))
            .font_family("Manrope")
            .text_size(px(11.5))
            .text_color(rgb(p.text))
            .bg(rgb(p.canvas))
            .border_b_1()
            .border_color(rgb(p.line))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(if compact { 4. } else { 8. }))
                    .child(
                        div()
                            .id("applications")
                            .w(px(24.))
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(img(mark).size(px(15.)).object_fit(ObjectFit::Contain))
                            .on_click(cx.listener(|this, _, _, cx| launcher::toggle(this.model.clone(), cx))),
                    )
                    .child(div().w(px(1.)).h(px(10.)).bg(rgb(p.line)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .children(workspaces.into_iter().map(|id| {
                                let occupancy = workspace_occupancy(&m.snapshot.clients, id);
                                let attention = wanting.contains(&id);
                                let selected = agent_workspaces::numbered_chip_selected(&m.snapshot, id);
                                let ws_compositor = compositor.clone();
                                div()
                                    .id(("workspace", id as usize))
                                    .relative()
                                    .border_b_2()
                                    .border_color(if attention || selected {
                                        rgb(p.accent)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .w(px(18.))
                                    .h(px(17.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .text_size(px(11.))
                                    .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .bg(rgb(if selected { p.accent } else { p.canvas }))
                                    .text_color(rgb(if selected {
                                        p.on_accent
                                    } else if occupancy == WorkspaceOccupancy::Visible {
                                        p.text
                                    } else {
                                        p.muted
                                    }))
                                    .hover(move |s| s.bg(rgb(if selected { p.accent } else { p.surface })))
                                    .child(id.to_string())
                                    .when(
                                        matches!(
                                            (occupancy, selected, attention),
                                            (
                                                WorkspaceOccupancy::Visible | WorkspaceOccupancy::AllMinimized,
                                                false,
                                                false
                                            ) | (WorkspaceOccupancy::AllMinimized, true, _)
                                        ),
                                        |d| {
                                            let indicator = match occupancy {
                                                WorkspaceOccupancy::Visible => {
                                                    div().size(px(3.)).rounded_full().bg(rgb(p.muted))
                                                }
                                                WorkspaceOccupancy::AllMinimized => div()
                                                    .size(px(3.))
                                                    .rounded_full()
                                                    .border_1()
                                                    .border_color(rgb(if selected { p.on_accent } else { p.muted })),
                                                WorkspaceOccupancy::Empty => div(),
                                            };
                                            d.child(
                                                div()
                                                    .absolute()
                                                    .left_0()
                                                    .right_0()
                                                    .bottom(px(0.))
                                                    .flex()
                                                    .justify_center()
                                                    .child(indicator),
                                            )
                                        },
                                    )
                                    .on_click(move |_, _, _| ws_compositor.focus_workspace(id))
                            })),
                    )
                    .when(!agent_chips.is_empty(), |d| {
                        d.child(div().w(px(1.)).h(px(10.)).bg(rgb(p.line))).child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .children(agent_chips.into_iter().enumerate().map(|(index, chip)| {
                                    let show_compositor = compositor.clone();
                                    let show_thread = chip.thread.clone();
                                    let menu_thread = chip.thread.clone();
                                    let title: SharedString = chip.title.clone().into();
                                    div()
                                        .id(("agent-workspace", index))
                                        .relative()
                                        .w(px(22.))
                                        .h(px(17.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .bg(rgb(if chip.visiting { p.accent } else { p.canvas }))
                                        .hover(move |s| s.bg(rgb(if chip.visiting { p.accent } else { p.surface })))
                                        .child(img(chip_mark.clone()).size(px(11.)).object_fit(ObjectFit::Contain))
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
                                        .on_click(move |_, _, _| {
                                            show_compositor.show_agent_workspace(show_thread.clone());
                                        })
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                                agent_workspaces::toggle_menu(
                                                    this.model.clone(),
                                                    menu_thread.clone(),
                                                    f32::from(event.position.x),
                                                    cx,
                                                );
                                            }),
                                        )
                                })),
                        )
                    })
                    .when(!title.is_empty() && (!compact || bar_w >= 720.), |d| {
                        d.child(div().w(px(1.)).h(px(10.)).bg(rgb(p.line))).child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(rgb(p.muted))
                                .text_ellipsis()
                                .child(title),
                        )
                    })
                    .when_some(before, |d, button| d.child(button.ml_auto()))
                    .child(yolo::switch(yolo_on, yolo_open, p).ml_auto().on_click(cx.listener(
                        |this, event: &ClickEvent, w, cx| {
                            let offset = event.position().x - w.viewport_size().width / 2.;
                            yolo::press_switch(this.model.clone(), offset, cx);
                        },
                    ))),
            )
            .child(
                div()
                    .id("clock")
                    .role(Role::Button)
                    .aria_label(format!("Calendar, {clock}"))
                    .aria_expanded(calendar_open)
                    .flex_none()
                    .h(px(18.))
                    .px(px(6.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .when(calendar_open, |d| d.bg(rgb(p.surface)))
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(clock)
                    .on_click(cx.listener(|this, _, _, cx| calendar::toggle(this.model.clone(), cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.))
                    .when_some(after, |d, button| d.child(button.mr_auto()))
                    .when_some(
                        m.agent
                            .state()
                            .root_sign()
                            .filter(|sign| *sign != agent::RootSign::Yolo),
                        |d, sign| {
                            let track = (m.mark_overlay.is_none()).then(|| (m.agent_view.clone(), 0., 0.));
                            d.child(render_root_sign(sign, p, track))
                        },
                    )
                    .when_some(
                        render_mark_pill(m.agent.state().mark(), m.agent.state().mark_highlighted(), p),
                        |d, pill| {
                            let show_stop = m.agent.state().mark_shows_stop();
                            let track = (m.mark_overlay.is_none()).then(|| (m.agent_view.clone(), 0., 0.));
                            d.child(pill).when(show_stop, |d| {
                                d.child(render_mark_stop(p, track).on_click(
                                    cx.listener(|this, _, _, cx| drawer::stop_all_from_mark(&this.model, cx)),
                                ))
                            })
                        },
                    )
                    .child({
                        let staged_quotes = m.agent.total_staged_quotes();
                        let drawer_up = m.agent_window.is_some();
                        let has_waiting_quotes = staged_quotes > 0 && !drawer_up;
                        let waiting_attention = matches!(m.agent.state().mark(), agent::Mark::Waiting) && !drawer_up;
                        let highlight = has_waiting_quotes || waiting_attention;
                        let icon_color = if has_waiting_quotes {
                            p.on_accent
                        } else if waiting_attention {
                            p.accent
                        } else {
                            p.muted
                        };
                        let mut btn = div()
                            .id("agent-summon")
                            .h(px(20.))
                            .px(px(if has_waiting_quotes { 6. } else { 4. }))
                            .min_w(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(has_waiting_quotes, |d| d.bg(rgb(p.accent)))
                            .when(!has_waiting_quotes, |d| {
                                d.hover(move |s| s.bg(rgb(p.surface)))
                                    .when(highlight, |d| d.bg(rgb(p.surface)))
                            })
                            .child(icon("robot", icon_color, 15.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                drawer::toggle_from_bar(&this.model, bar_w, cx);
                            }));
                        if has_waiting_quotes {
                            btn = btn.child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.on_accent))
                                    .child(staged_quotes.to_string()),
                            );
                        }
                        btn
                    })
                    .child(
                        div()
                            .id("theme-switcher")
                            .w(px(24.))
                            .h(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(icon("palette", p.muted, 15.))
                            .on_click(
                                cx.listener(|this, _, _, cx| appearance::toggle_theme_switcher(this.model.clone(), cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("lock")
                            .w(px(22.))
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(icon("lock", p.muted, 13.5))
                            .on_click(move |_, _, _| lock_compositor.lock(true)),
                    )
                    .child(
                        div()
                            .id("quick-settings")
                            .w(px(22.))
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(quick_settings_open, |d| d.bg(rgb(p.surface)))
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(icon(
                                "settings",
                                if quick_settings_open { p.accent } else { p.muted },
                                13.5,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| quick_settings::toggle(this.model.clone(), cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests;
