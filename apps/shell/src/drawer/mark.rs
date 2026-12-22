// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::ThreadState;
use gpui::{prelude::*, *};

use crate::{agent, model::Model, theme, ui::icon};

pub(crate) fn bar_mark_asset(preferences: &theme::Preferences) -> &'static str {
    if preferences.studio {
        "mark-frost"
    } else if matches!(preferences.theme, theme::Theme::Dark) {
        "mark-micro"
    } else {
        "mark-dark"
    }
}

/// The height of the mark's chips: grown beside the person's text, inside the bar.
pub(crate) fn chip_height(p: theme::Palette) -> Pixels {
    p.grow(18.).min(p.grow(crate::ui::BAR_HEIGHT) - px(2.))
}

pub(crate) fn activity_summary(m: &Model) -> Option<String> {
    let state = m.agent.state();
    if m.snapshot.locked
        || m.agent.stopping()
        || !matches!(state.mark(), agent::Mark::Working | agent::Mark::Waiting)
        || state.ask_threads().is_empty() && !m.agent.has_marked_threads()
    {
        return None;
    }
    let activity = super::rows::Activity::live(m.agent.marked_threads(), m.agent.stopping_threads());
    let asks = state.ask_threads();
    let others = |work: &[super::rows::ActivityTarget]| {
        work.iter()
            .filter(|target| !asks.iter().any(|thread| thread == target.thread()))
            .count()
    };
    let waiting = others(&activity.waiting) + asks.len();
    let working = others(&activity.working);
    match (waiting, working) {
        (0, 0) => None,
        (0, _) => Some(format!("{working} working")),
        (_, 0) => Some(format!("{waiting} waiting")),
        _ => Some(format!("{waiting} waiting · {working} working")),
    }
}

#[derive(Clone, Copy)]
struct Hover {
    mark: agent::Mark,
    revision: u64,
    x: Pixels,
}

impl Hover {
    fn changed(self, mark: agent::Mark, revision: u64) -> bool {
        self.mark != mark || self.revision != revision
    }
}

pub(crate) fn activity_mark<V: 'static>(
    model: &Entity<Model>,
    strip: Size<Pixels>,
    bar: bool,
    fit: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> (Option<Stateful<Div>>, Option<Div>) {
    let can_hover = {
        let m = model.read(cx);
        !m.snapshot.locked
            && m.active_popover.is_none()
            && !m.agent.stopping()
            && matches!(
                m.agent.state().mark(),
                agent::Mark::Waiting | agent::Mark::Working | agent::Mark::Done
            )
    };
    let hover = can_hover.then(|| window.use_state(cx, |_, _| None::<Hover>));
    let applied = window.use_state(cx, |_, _| None::<Size<Pixels>>);
    let (p, output, preview) = {
        let m = model.read(cx);
        let p = if bar {
            crate::ui::display_palette(m.palette(), strip.width.into())
        } else {
            m.palette()
        };
        let output = if bar {
            m.displays.first().cloned().unwrap_or_default()
        } else {
            m.mark_overlay
                .as_ref()
                .map_or_else(String::new, |(_, output)| output.clone())
        };
        let preview = hover.as_ref().and_then(|h| *h.read(cx)).and_then(|shown| {
            let changed = shown.changed(m.agent.state().mark(), m.agent.mark_revision());
            let label = activity_summary(m).or_else(|| changed.then(|| "Activity changed".to_owned()))?;
            let hint = if changed {
                "Click to refresh"
            } else {
                "Super+Space · Agent Activity"
            };
            Some((shown.x, label, hint))
        });
        (p, output, preview)
    };
    let pill = activity_pill(model, &output, bar.then(|| strip.width.into()), hover.clone(), cx).map(|pill| {
        let agent = &model.read(cx).agent;
        let (mark, revision) = (agent.state().mark(), agent.mark_revision());
        div()
            .id("agent-mark-hover")
            .flex_none()
            .when_some(hover, |target, hover| {
                let released = hover.clone();
                target
                    .on_mouse_up(MouseButton::Left, move |event, w, cx| {
                        refresh_changed(&released, mark, revision, event.position.x, w, cx);
                    })
                    .on_hover(move |entered, w, cx| {
                        hover.update(cx, |shown, cx| {
                            if !entered {
                                *shown = None;
                            } else if mark != agent::Mark::Done {
                                shown.get_or_insert(Hover {
                                    mark,
                                    revision,
                                    x: w.mouse_position().x,
                                });
                            }
                            cx.notify();
                            w.refresh();
                        });
                    })
            })
            .child(fit(pill))
    });
    let line = p.grow(17.);
    let mut wanted = strip;
    if preview.is_some() {
        wanted.height += line * 2. + px(18.);
    }
    let viewport = window.viewport_size();
    if (viewport.width - wanted.width).abs() >= px(1.) || (viewport.height - wanted.height).abs() >= px(1.) {
        cx.defer_in(window, move |_, w, _| {
            w.resize(wanted);
            if bar {
                w.set_exclusive_zone(strip.height);
            }
        });
    }
    let region = (wanted.height.max(viewport.height) > strip.height + px(1.)).then_some(strip);
    if *applied.read(cx) != region {
        applied.update(cx, |applied, _| *applied = region);
        let bounds = region.map(|strip| Bounds::new(Point::default(), strip));
        window.set_input_region(bounds.as_ref().map(std::slice::from_ref));
    }
    let preview = preview.map(|(x, label, hint)| {
        let edge = px(4.);
        let width = p.grow(220.).min(strip.width - edge * 2.);
        let left = (x - width / 2.).min(strip.width - edge - width).max(edge);
        div().absolute().top(strip.height + px(4.)).left(left).w(width).child(
            div()
                .id("agent-mark-preview")
                .role(Role::Status)
                .aria_label(label.clone())
                .aria_description(hint)
                .px(px(8.))
                .py(px(4.))
                .rounded(px(super::style::RADIUS_S))
                .bg(rgb(p.elevated()))
                .border_1()
                .border_color(rgb(p.line))
                .font(p.interface.font())
                .line_height(line)
                .text_size(p.interface.px(super::style::SMALL))
                .text_color(rgb(p.text))
                .child(div().text_ellipsis().font_weight(p.interface.emphasis()).child(label))
                .child(div().text_ellipsis().text_color(rgb(p.muted)).child(hint)),
        )
    });
    (pill, preview)
}

fn refresh_changed(
    hover: &Entity<Option<Hover>>,
    mark: agent::Mark,
    revision: u64,
    x: Pixels,
    w: &mut Window,
    cx: &mut App,
) -> bool {
    let changed = hover.read(cx).is_some_and(|old| old.changed(mark, revision));
    if changed {
        hover.update(cx, |shown, cx| {
            *shown = Some(Hover { mark, revision, x });
            cx.notify();
        });
        w.refresh();
    }
    changed
}

fn activity_pill(
    model: &Entity<Model>,
    output: &str,
    bar_width: Option<f32>,
    hover: Option<Entity<Option<Hover>>>,
    cx: &App,
) -> Option<Stateful<Div>> {
    let m = model.read(cx);
    let state = m.agent.state();
    let mark = state.mark();
    let p = bar_width.map_or(m.palette(), |width| crate::ui::display_palette(m.palette(), width));
    if m.agent.stopping() {
        return Some(
            div()
                .id("agent-mark-stopping")
                .role(Role::Status)
                .aria_label("Agent stopping")
                .h(chip_height(p))
                .px(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.muted))
                .text_size(p.interface.px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child("Stopping"),
        );
    }
    let revision = m.agent.mark_revision();
    let result = if mark == agent::Mark::Done && state.connected() {
        let mut threads = m.agent.finished_away();
        match (threads.next(), threads.next()) {
            (Some(t), None) => Results::One(&t.state),
            (Some(_), Some(_)) => Results::Several,
            _ if !m.agent.drawer_up() => Results::Pending,
            _ => Results::None,
        }
    } else {
        Results::None
    };
    let pill = render_mark_pill(mark, state.mark_highlighted(), p, result, revision)?;
    let label = match mark {
        agent::Mark::Waiting if !state.ask_threads().is_empty() || m.agent.has_marked_threads() => {
            "Open waiting requests"
        }
        agent::Mark::Working if m.agent.has_marked_threads() => "Open working threads",
        agent::Mark::Done if matches!(result, Results::One(_)) => "Open finished thread",
        agent::Mark::Done if matches!(result, Results::Several) => "Choose a finished thread",
        _ => {
            let label = match (mark, result) {
                (agent::Mark::Idle, _) => "looking",
                (_, Results::Pending) => "finished",
                _ => mark.label(),
            };
            return Some(pill.role(Role::Status).aria_label(format!("Agent {label}")));
        }
    };
    let model = model.clone();
    let output = output.to_owned();
    let ink = if mark == agent::Mark::Waiting {
        p.warning()
    } else {
        p.focus
    };
    let highlighted = mark == agent::Mark::Done || mark == agent::Mark::Working && state.mark_highlighted();
    let hover_fill = crowbar_theme::mix(p.surface, ink, 0.15);
    Some(
        pill.role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .hover(move |s| {
                if highlighted {
                    s.underline()
                } else {
                    s.bg(rgb(hover_fill))
                        .text_color(rgb(crowbar_theme::ensure_contrast(p.text, hover_fill, 4.5)))
                }
            })
            .on_click(move |event, window, cx| {
                if let Some(hover) = &hover {
                    if refresh_changed(hover, mark, revision, window.mouse_position().x, window, cx) {
                        return;
                    }
                    hover.update(cx, |shown, _| *shown = None);
                    window.refresh();
                }
                if event.click_count() <= 1
                    && let Some(width) =
                        bar_width.or_else(|| crate::ui::layer_display_size(window, cx).map(|s| s.width.into()))
                {
                    let model = model.clone();
                    let output = output.clone();
                    let display = window.display(cx).map(|d| d.id());
                    cx.defer(move |cx| {
                        if model.read(cx).agent.mark_revision() == revision {
                            super::open_from_mark(&model, mark, output, width, display, cx);
                        }
                    });
                }
            }),
    )
}

#[derive(Clone, Copy)]
enum Results<'a> {
    None,
    Pending,
    One(&'a ThreadState),
    Several,
}

fn render_mark_pill(
    mark: agent::Mark,
    highlight: bool,
    p: theme::Palette,
    result: Results<'_>,
    revision: u64,
) -> Option<Stateful<Div>> {
    match mark {
        agent::Mark::Idle if highlight => Some(
            div()
                .id("agent-mark")
                .h(chip_height(p))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(p.accent))
                .text_size(p.interface.px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.on_accent))
                .child(div().size(px(6.)).rounded_full().bg(rgb(p.on_accent)))
                .child("Looking"),
        ),
        agent::Mark::Idle => None,
        agent::Mark::Working => Some(
            div()
                .id(("agent-mark-working", revision))
                .h(chip_height(p))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(if highlight { p.accent } else { p.surface }))
                .when(!highlight, |d| d.border_1().border_color(rgb(p.focus)))
                .text_size(p.interface.px(10.5))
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
                .h(chip_height(p))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(p.accent))
                .text_size(p.interface.px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.on_accent))
                .child(icon("pointer", p.on_accent, 10.))
                .child("Using"),
        ),
        agent::Mark::Looking => Some(
            div()
                .id("agent-mark")
                .h(chip_height(p))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(rgb(if highlight { p.accent } else { p.surface }))
                .when(!highlight, |d| d.border_1().border_color(rgb(p.focus)))
                .text_size(p.interface.px(10.5))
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
                .id(("agent-mark-waiting", revision))
                .h(chip_height(p))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(4.))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.warning()))
                .text_size(p.interface.px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(p.icon(crowbar_ui::Icon::Clock, p.warning(), 10.).flex_none())
                .child("Waiting"),
        ),
        agent::Mark::Done => {
            let (title, outline) = match result {
                Results::One(ThreadState::Failed) => ("Failed", Some(p.danger())),
                Results::One(ThreadState::Interrupted) => ("Review", Some(p.danger())),
                Results::One(ThreadState::Stopped) => ("Stopped", Some(p.muted)),
                Results::Several => ("Results", None),
                Results::Pending => ("Finished", Some(p.muted)),
                _ => ("Done", None),
            };
            Some(
                div()
                    .id(("agent-mark-finished", revision))
                    .h(chip_height(p))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .bg(rgb(if outline.is_some() { p.surface } else { p.accent }))
                    .when_some(outline, |d, ink| d.border_1().border_color(rgb(ink)))
                    .text_size(p.interface.px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if outline.is_some() { p.text } else { p.on_accent }))
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(rgb(outline.unwrap_or(p.on_accent))),
                    )
                    .child(
                        div()
                            .id("agent-result")
                            .role(Role::Label)
                            .aria_label(title)
                            .child(title),
                    ),
            )
        }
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
        .h(chip_height(p))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .text_size(p.interface.px(10.5))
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
        .role(Role::Button)
        .aria_label("Stop")
        .aria_description("Stop the Agent across all threads")
        .aria_keyshortcuts("Meta+Escape")
        .relative()
        .h(chip_height(p))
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
        .text_size(p.interface.px(10.5))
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
                    assert!(super::render_mark_pill(state, highlight, p, super::Results::None, 0).is_some());
                }
            }
            assert!(contrast_ratio(p.focus, p.surface) >= 3.0, "{name} working");
            assert!(contrast_ratio(p.accent, p.surface) >= 3.0, "{name} waiting");
            assert!(contrast_ratio(p.warning(), p.surface) >= 3.0, "{name} waiting clock");
            for ink in [p.focus, p.warning()] {
                assert!(
                    contrast_ratio(ink, mix(p.surface, ink, 0.15)) >= 3.0,
                    "{name} activity hover"
                );
            }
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
        assert!(super::render_mark_pill(crate::agent::Mark::Idle, false, palette, super::Results::None, 0).is_none());
        assert!(super::render_mark_pill(crate::agent::Mark::Idle, true, palette, super::Results::None, 0).is_some());
        assert!(super::render_mark_pill(crate::agent::Mark::Using, false, palette, super::Results::None, 0).is_some());
        assert!(super::render_mark_pill(crate::agent::Mark::Using, true, palette, super::Results::None, 0).is_some());
    }
}
