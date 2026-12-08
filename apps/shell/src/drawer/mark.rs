// SPDX-License-Identifier: MIT
use gpui::{prelude::*, *};

use super::{stop_all_from_mark, yolo_off_from_mark};
use crate::{
    agent, theme,
    ui::{Model, icon},
};

pub(crate) fn bar_mark_asset(preferences: &theme::Preferences) -> &'static str {
    if preferences.studio {
        "mark-frost"
    } else if matches!(preferences.theme, theme::Theme::Dark) {
        "mark-micro"
    } else {
        "mark-dark"
    }
}

pub(crate) fn render_mark_pill(mark: agent::Mark, highlight: bool, p: theme::Palette) -> Option<Stateful<Div>> {
    match mark {
        agent::Mark::Idle if highlight => Some(
            div()
                .id("agent-mark")
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(p.accent))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.on_accent))
                .child(div().size(px(6.)).rounded_full().bg(rgb(p.on_accent)))
                .child("Looking"),
        ),
        agent::Mark::Idle => None,
        agent::Mark::Working => Some(
            div()
                .id("agent-mark")
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(if highlight { p.accent } else { p.surface }))
                .when(!highlight, |d| d.border_1().border_color(rgb(p.focus)))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if highlight { p.on_accent } else { p.text }))
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(if highlight { p.on_accent } else { p.focus })),
                )
                .child("Working"),
        ),
        agent::Mark::Using => Some(
            div()
                .id("agent-mark")
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(p.accent))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.on_accent))
                .child(icon("pointer", p.on_accent, 10.))
                .child("Using"),
        ),
        agent::Mark::Looking => Some(
            div()
                .id("agent-mark")
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(if highlight { p.accent } else { p.surface }))
                .when(!highlight, |d| d.border_1().border_color(rgb(p.focus)))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if highlight { p.on_accent } else { p.text }))
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(if highlight { p.on_accent } else { p.focus })),
                )
                .child("Looking"),
        ),
        agent::Mark::Waiting => Some(
            div()
                .id("agent-mark")
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.accent))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(div().size(px(7.)).rounded_full().border_2().border_color(rgb(p.accent)))
                .child("Waiting"),
        ),
        agent::Mark::Done => Some(
            div()
                .id("agent-mark")
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(p.accent))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.on_accent))
                .child(div().size(px(6.)).rounded_full().bg(rgb(p.on_accent)))
                .child("Done"),
        ),
    }
}

/// What the mark shows of root beside its state (ADR 0054). YOLO mode is a
/// filled amber `YOLO ✕` that turns it off in one click; a thread's root
/// allowance is a quiet amber-ringed `Root`, turned off in its thread.
pub(crate) fn render_root_sign(
    sign: agent::RootSign,
    p: theme::Palette,
    track: Option<(std::sync::Arc<std::sync::Mutex<agent::AgentViewSnapshot>>, f32, f32)>,
) -> Stateful<Div> {
    let amber = crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0);
    let pill = div()
        .h(px(18.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD);
    match sign {
        agent::RootSign::Yolo => {
            let hover = crowbar_theme::mix(amber, p.canvas, 0.18);
            pill.id("agent-mark-yolo")
                .relative()
                .bg(rgb(amber))
                .text_color(rgb(p.canvas))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(hover)))
                .child("YOLO")
                .child(icon("close", p.canvas, 10.))
                .when_some(track, |d, (view, ox, oy)| {
                    d.child(
                        canvas(
                            move |bounds, _, _| record_mark_bounds(view.clone(), ox, oy, bounds, MarkControl::Yolo),
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                })
        }
        agent::RootSign::Allowance => pill
            .id("agent-mark-root")
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(amber))
            .text_color(rgb(crowbar_theme::ensure_contrast(p.warning(), p.surface, 4.5)))
            .child("Root"),
    }
}

#[derive(Clone, Copy)]
enum MarkControl {
    Stop,
    Yolo,
}

fn record_mark_stop_bounds(
    agent_view: std::sync::Arc<std::sync::Mutex<agent::AgentViewSnapshot>>,
    offset_x: f32,
    offset_y: f32,
    bounds: Bounds<Pixels>,
) {
    record_mark_bounds(agent_view, offset_x, offset_y, bounds, MarkControl::Stop);
}

fn record_mark_bounds(
    agent_view: std::sync::Arc<std::sync::Mutex<agent::AgentViewSnapshot>>,
    offset_x: f32,
    offset_y: f32,
    bounds: Bounds<Pixels>,
    control: MarkControl,
) {
    let round = |v: f32| (v * 10.).round() / 10.;
    let (x, y, w, h): (f32, f32, f32, f32) = (
        bounds.origin.x.into(),
        bounds.origin.y.into(),
        bounds.size.width.into(),
        bounds.size.height.into(),
    );
    if let Ok(mut view) = agent_view.lock() {
        let (slot, id) = match control {
            MarkControl::Stop => (&mut view.mark_stop, "agent-mark-stop"),
            MarkControl::Yolo => (&mut view.mark_yolo, "agent-mark-yolo"),
        };
        *slot = Some(agent::ControlBounds {
            id: id.into(),
            x: round(offset_x + x),
            y: round(offset_y + y),
            w: round(w),
            h: round(h),
        });
    }
}

pub(crate) fn render_mark_stop(
    p: theme::Palette,
    track: Option<(std::sync::Arc<std::sync::Mutex<agent::AgentViewSnapshot>>, f32, f32)>,
) -> Stateful<Div> {
    let danger = crowbar_theme::ensure_contrast(p.danger(), p.surface, 4.5);
    let hover_bg = crowbar_theme::mix(p.surface, danger, 0.16);
    div()
        .id("agent-mark-stop")
        .relative()
        .h(px(18.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(danger))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(hover_bg)))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(danger))
        .child(div().size(px(6.)).rounded(px(1.5)).bg(rgb(danger)))
        .child("Stop")
        .when_some(track, |d, (view, ox, oy)| {
            d.child(
                canvas(
                    move |bounds, _, _| record_mark_stop_bounds(view.clone(), ox, oy, bounds),
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
        })
}

pub(crate) struct MarkOverlay {
    pub(crate) model: Entity<Model>,
}

impl Render for MarkOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let mark_state = m.agent.state().mark;
        let show_stop = m.agent.state().mark_shows_stop();
        let mark_highlight = m.agent.state().take_highlight || m.agent.state().any_capture_stream_active();
        let pill = render_mark_pill(mark_state, mark_highlight, p);
        let root_sign = m.agent.state().root_sign();
        let agent_view = m.agent_view.clone();
        // Measure the overlay's own display width first because it may be on another display than the bar.
        let display_width = window
            .display(cx)
            .map(|display| display.bounds().size.width.into())
            .or_else(|| agent_view.lock().ok().map(|v| v.bar_width))
            .unwrap_or(0.);
        let overlay_w: f32 = window.viewport_size().width.into();
        let offset_x = (display_width - overlay_w - 12.).max(0.);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .font_family("Manrope")
            .when(pill.is_some() || root_sign.is_some(), |d| {
                d.child(
                    div()
                        .px(px(4.))
                        .py(px(3.))
                        .rounded(px(7.))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.line))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when_some(root_sign, |row, sign| {
                            row.child(
                                render_root_sign(sign, p, Some((agent_view.clone(), offset_x, 8.))).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if sign == agent::RootSign::Yolo {
                                            yolo_off_from_mark(&this.model, cx);
                                        }
                                    }),
                                ),
                            )
                        })
                        .when_some(pill, gpui::ParentElement::child)
                        .when(show_stop, |row| {
                            row.child(
                                render_mark_stop(p, Some((agent_view.clone(), offset_x, 8.)))
                                    .on_click(cx.listener(|this, _, _, cx| stop_all_from_mark(&this.model, cx))),
                            )
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::bar_mark_asset;
    use crate::theme::{Preferences, Theme};

    #[test]
    fn bar_mark_matches_theme_and_studio_override() {
        assert_eq!(bar_mark_asset(&Preferences::default()), "mark-micro");
        assert_eq!(
            bar_mark_asset(&Preferences {
                theme: Theme::Light,
                ..Default::default()
            }),
            "mark-dark"
        );
        assert_eq!(
            bar_mark_asset(&Preferences {
                theme: Theme::WarmPaper,
                ..Default::default()
            }),
            "mark-dark"
        );
        assert_eq!(
            bar_mark_asset(&Preferences {
                theme: Theme::Light,
                studio: true,
                ..Default::default()
            }),
            "mark-frost"
        );
    }

    #[test]
    fn yolo_modes_state_and_a_root_allowance_draw_as_their_own_pills() {
        let palette = crate::theme::Palette::default();
        for sign in [crate::agent::RootSign::Yolo, crate::agent::RootSign::Allowance] {
            let _ = super::render_root_sign(sign, palette, None);
        }
        for theme in [crate::theme::Theme::Dark, crate::theme::Theme::Light] {
            let p = crate::theme::Palette::for_preferences(&crate::theme::Preferences {
                theme,
                ..Default::default()
            });
            let amber = crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0);
            assert!(crowbar_theme::contrast_ratio(amber, p.canvas) >= 3.0, "{theme:?}");
        }
    }

    #[test]
    fn render_mark_pill_produces_using_pill_and_hides_unhighlighted_idle() {
        let palette = crate::theme::Palette::default();
        assert!(super::render_mark_pill(crate::agent::Mark::Idle, false, palette).is_none());
        assert!(super::render_mark_pill(crate::agent::Mark::Idle, true, palette).is_some());
        assert!(super::render_mark_pill(crate::agent::Mark::Using, false, palette).is_some());
        assert!(super::render_mark_pill(crate::agent::Mark::Using, true, palette).is_some());
    }
}
