// SPDX-License-Identifier: MIT
use gpui::{prelude::*, *};

use crate::{agent, theme, ui::icon};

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

fn yolo_fills(warning: u32, canvas: u32) -> (u32, u32) {
    let amber = crowbar_theme::ensure_contrast(warning, canvas, 4.5);
    let hover = crowbar_theme::mix(amber, canvas, 0.18);
    (amber, crowbar_theme::ensure_contrast(hover, canvas, 4.5))
}

/// What the mark shows of root beside its state. YOLO mode is a
/// filled amber `YOLO ✕` that turns it off in one click; a thread's root
/// allowance is a quiet amber-ringed `Root`, turned off in its thread.
pub(crate) fn render_root_sign(
    sign: agent::RootSign,
    p: theme::Palette,
    track: Option<(std::sync::Arc<std::sync::Mutex<agent::AgentViewSnapshot>>, f32, f32)>,
) -> Stateful<Div> {
    let (amber, hover) = yolo_fills(p.warning(), p.canvas);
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
        agent::RootSign::Yolo => pill
            .id("agent-mark-yolo")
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
            }),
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
    fn nullkeel_keeps_agent_states_stop_and_root_labels_legible() {
        use crate::agent::Mark;
        use crowbar_theme::{contrast_ratio, mix};

        for (name, p) in crate::theme::nullkeel_palettes() {
            for state in [Mark::Working, Mark::Looking, Mark::Using, Mark::Waiting, Mark::Done] {
                for highlight in [false, true] {
                    assert!(super::render_mark_pill(state, highlight, p).is_some());
                }
            }
            assert!(contrast_ratio(p.focus, p.surface) >= 3.0, "{name} working");
            assert!(contrast_ratio(p.accent, p.surface) >= 3.0, "{name} waiting");
            let (amber, hover) = super::yolo_fills(p.warning(), p.canvas);
            for (label, ink, ground) in [
                ("state", p.text, p.surface),
                ("highlight", p.on_accent, p.accent),
                ("Stop", p.danger(), p.surface),
                ("Stop hover", p.danger(), mix(p.surface, p.danger(), 0.16)),
                ("Root", p.warning(), p.surface),
                ("YOLO", p.canvas, amber),
                ("YOLO hover", p.canvas, hover),
            ] {
                assert!(contrast_ratio(ink, ground) >= 4.5, "{name} {label}");
            }
        }
    }

    #[test]
    fn the_yolo_label_keeps_its_contrast_on_hover_with_pale_canvases() {
        for (warning, canvas) in [(0x795414, 0xe5e5e2), (0x7a5900, 0xf7ede2)] {
            let (base, hover) = super::yolo_fills(warning, canvas);
            assert_ne!(base, hover);
            for fill in [base, hover] {
                assert!(crowbar_theme::contrast_ratio(canvas, fill) >= 4.5, "{fill:06x}");
            }
        }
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
