// SPDX-License-Identifier: MIT
use super::{Edge, Leave, Move, Saving, Trim, answer, go, holds, mark, media, save, stop, try_leave};
use crate::{
    app::{Document, Viewer},
    media::Control,
    media_view, render,
};
use crowbar_ui::{ButtonVariant, UiPalette, action_button, focus::FocusPool};
use gpui::{
    AnyElement, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels,
    Role, Window, canvas, div, img, prelude::*, px, relative, rgb, rgba,
};
use std::{path::Path, time::Duration};

pub(super) const START: &str = "Trim start";
pub(super) const END: &str = "Trim end";
pub(super) const SAVE: &str = "Save";
pub(super) const REPLACE: &str = "Replace original";
pub(super) const STOP: &str = "Stop saving";
pub(super) const KEEP: &str = "Keep";
const LEAVE: &str = "Leave";
const POSITION: &str = "Playback position";
const PLAY: &str = "Play";
const CANCEL: &str = "Cancel";

const HANDLE: f32 = 24.;
const TRACK: f32 = 52.;
const SECOND: i64 = 1_000_000;

/// What the pointer drags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Grip {
    /// A handle, where the pointer took it and where it was drawn then.
    Edge {
        edge: Edge,
        from: Pixels,
        place: u64,
    },
    Position,
}

/// A time to the millisecond, since a frame is shorter than a second.
pub(super) fn precise(micros: u64) -> String {
    let ms = micros.saturating_add(500) / 1000;
    let (hours, minutes, seconds, ms) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{ms:03}")
    } else {
        format!("{minutes}:{seconds:02}.{ms:03}")
    }
}

/// How much longer a save takes that wrote `written` of `whole` in `spent`.
pub(super) fn remaining(spent: Duration, written: u64, whole: u64) -> Option<Duration> {
    if spent < Duration::from_secs(3) || written == 0 || written * 100 < whole {
        return None;
    }
    let left = spent.as_secs_f64() * whole.saturating_sub(written) as f64 / written as f64;
    Duration::try_from_secs_f64(left).ok()
}

pub(super) fn left(time: Duration) -> String {
    match time.as_secs() {
        0..=9 => "a few seconds left".into(),
        seconds @ 10..=50 => format!("about {} seconds left", seconds.div_ceil(10) * 10),
        seconds @ 51..=5399 => match seconds.div_ceil(60) {
            1 => "about a minute left".into(),
            minutes => format!("about {minutes} minutes left"),
        },
        seconds => format!("about {:.1} hours left", seconds as f64 / 3600.),
    }
}

impl Saving {
    fn share(&self, whole: u64) -> f32 {
        (self.course.written() as f32 / whole.max(1) as f32).clamp(0., 1.)
    }

    fn says(&self, whole: u64) -> String {
        if self.course.was_stopped() {
            return "Stopping…".into();
        }
        if self.course.goes_through() {
            return "Putting the new file in place…".into();
        }
        if self.course.finishing() {
            return "Finishing…".into();
        }
        let written = self.course.written();
        if written == 0 {
            return "Preparing…".into();
        }
        let percent = (self.share(whole) * 100.).floor();
        let left = self
            .began
            .and_then(|(since, before)| {
                let spent = since.elapsed();
                remaining(spent, written.saturating_sub(before), whole.saturating_sub(before))
            })
            .map(left);
        left.map_or_else(
            || format!("Saving… {percent}%"),
            |left| format!("Saving… {percent}%, {left}"),
        )
    }
}

fn time_at(trim: &Trim, x: Pixels) -> Option<u64> {
    let track = trim.track.get()?;
    let share = f32::from(x - track.origin.x) / f32::from(track.size.width).max(1.);
    Some((trim.range.length() as f64 * f64::from(share.clamp(0., 1.))) as u64)
}

fn drag(view: &mut Viewer, event: &MouseMoveEvent, cx: &mut Context<Viewer>) {
    let Some(trim) = &mut view.trim else { return };
    let Some(grip) = trim.dragging else { return };
    if event.pressed_button != Some(MouseButton::Left) {
        trim.dragging = None;
        return;
    }
    match grip {
        Grip::Edge { edge, from, place } => {
            let Some(track) = trim.track.get() else { return };
            let share = f64::from(f32::from(event.position.x - from)) / f64::from(f32::from(track.size.width).max(1.));
            let at = (place as f64 + share * trim.range.length() as f64).max(0.) as u64;
            let to = match edge {
                Edge::Start => Move::To(at),
                Edge::End => Move::Until(at),
            };
            go(view, edge, to, cx);
        }
        Grip::Position => {
            if let Some(at) = time_at(trim, event.position.x) {
                media_view::control(view, Control::Seek(at / 1000), cx);
            }
        }
    }
}

fn focused(trim: &Trim, key: &'static str, w: &Window) -> bool {
    trim.focus.get(&key).is_some_and(|handle| handle.is_focused(w))
}

fn key(view: &mut Viewer, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Viewer>) {
    let Some(trim) = &view.trim else { return };
    let (stroke, held) = (&event.keystroke, &event.keystroke.modifiers);
    let asking = trim.asking.is_some();
    let edge = [(START, Edge::Start), (END, Edge::End)]
        .into_iter()
        .find_map(|(name, edge)| focused(trim, name, w).then_some(edge));
    let length = trim.range.length();
    if held.alt || held.platform {
        return;
    }
    match (stroke.key.as_str(), held.control) {
        ("tab", false) if asking => {
            let other = if focused(trim, KEEP, w) { LEAVE } else { KEEP };
            if let Some(other) = trim.focus.get(&other).cloned() {
                other.focus(w, cx);
            }
        }
        ("tab", false) if held.shift => w.focus_prev(cx),
        ("tab", false) => w.focus_next(cx),
        ("escape", false) if asking => answer(view, false, w, cx),
        ("q", true) => {
            if view.may_close(w, cx) {
                w.remove_window();
            }
        }
        _ if asking => return,
        ("escape", false) => try_leave(view, Leave::Trim, w, cx),
        ("o", true) => try_leave(view, Leave::Open, w, cx),
        ("s", true) => save(view, false, w, cx),
        (_, true) => return,
        _ if trim.saving.is_some() => return,
        (direction @ ("left" | "right"), false) => {
            let sign = if direction == "left" { -1 } else { 1 };
            match edge {
                Some(edge) if held.shift => {
                    let from = trim.range.time(edge);
                    go(
                        view,
                        edge,
                        Move::To(from.saturating_add_signed(sign * SECOND).min(length)),
                        cx,
                    );
                }
                Some(edge) => go(view, edge, Move::Steps(sign), cx),
                None => media_view::seek_relative(view, sign * if held.shift { 1000 } else { 5000 }, cx),
            }
        }
        (end @ ("home" | "end"), false) => {
            let to = if end == "home" { 0 } else { length };
            match edge {
                Some(edge) => go(view, edge, Move::To(to), cx),
                None => media_view::control(view, Control::Seek(to / 1000), cx),
            }
        }
        ("space", false) => media_view::toggle(view, cx),
        ("i", false) => mark(view, Edge::Start, cx),
        ("o", false) => mark(view, Edge::End, cx),
        ("," | ".", false) => media_view::frame(view, stroke.key == ".", cx),
        ("m", false) => media_view::mute(view, cx),
        ("up" | "down", false) => media_view::volume(view, stroke.key == "up", cx),
        _ => return,
    }
    cx.stop_propagation();
    w.prevent_default();
}

fn handle(
    trim: &Trim,
    edge: Edge,
    focus: &FocusHandle,
    p: UiPalette,
    w: &Window,
    cx: &Context<Viewer>,
) -> impl IntoElement + use<> {
    let (name, id) = match edge {
        Edge::Start => (START, "trim-start"),
        Edge::End => (END, "trim-end"),
    };
    let frame = trim.range.frame(edge);
    let other = trim.range.frame(match edge {
        Edge::Start => Edge::End,
        Edge::End => Edge::Start,
    });
    let place = trim.range.place(edge) as f32 / trim.range.length().max(1) as f32;
    let lasts = frame.end.saturating_sub(frame.start).max(1) as f64 / 1000.;
    let time = trim.range.time(edge);
    let (least, most) = match edge {
        Edge::Start => (0, other.start),
        Edge::End => (other.start, trim.range.length()),
    };
    let editable = trim.is_editable();
    let left = if edge == Edge::Start { -HANDLE } else { 0. };
    let element = div().id(id);
    render::slider(
        element,
        time as f64 / 1000.,
        most as f64 / 1000.,
        lasts,
        cx,
        move |view, ms, cx| {
            go(view, edge, Move::To((ms * 1000.).round() as u64), cx);
        },
    )
    .track_focus(focus)
    .debug_selector(move || name.into())
    .aria_label(name)
    .aria_min_numeric_value(least as f64 / 1000.)
    .aria_value(precise(time))
    .aria_disabled(!editable)
    .aria_keyshortcuts("ArrowLeft ArrowRight Shift+ArrowLeft Shift+ArrowRight Home End")
    .absolute()
    .top_0()
    .left(relative(place))
    .ml(px(left))
    .w(px(HANDLE))
    .h_full()
    .flex()
    .items_center()
    .justify_center()
    .bg(rgb(p.accent))
    .map(|grip| match edge {
        Edge::Start => grip.rounded_l(px(6.)),
        Edge::End => grip.rounded_r(px(6.)),
    })
    .when(!editable, |grip| grip.opacity(0.5))
    .when(editable, gpui::Styled::cursor_ew_resize)
    .when(focus.is_focused(w), |grip| {
        grip.child(
            div()
                .absolute()
                .inset_0()
                .border_2()
                .border_dashed()
                .border_color(rgb(p.on_accent)),
        )
    })
    .child(div().w(px(2.)).h(px(20.)).rounded(px(1.)).bg(rgb(p.on_accent)))
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |view, event: &MouseDownEvent, w, cx| {
            cx.stop_propagation();
            let Some(trim) = view.trim.as_mut().filter(|trim| trim.is_editable()) else {
                return;
            };
            trim.dragging = Some(Grip::Edge {
                edge,
                from: event.position.x,
                place: trim.range.place(edge),
            });
            trim.focus.handle(name, cx).focus(w, cx);
            super::show(view, edge);
            cx.notify();
        }),
    )
}

fn track(view: &Viewer, trim: &Trim, focus: [&FocusHandle; 3], w: &Window, cx: &Context<Viewer>) -> AnyElement {
    let p = view.palette;
    let Some(Document::Media(media)) = &view.document else {
        return div().into_any_element();
    };
    let length = trim.range.length().max(1);
    let share = |time: u64| relative((time as f32 / length as f32).clamp(0., 1.));
    let (from, to) = (trim.range.place(Edge::Start), trim.range.place(Edge::End));
    let strip = media.strip();
    let cut = rgba((p.canvas << 8) | 0xb8);
    let (paint, down) = (trim.track.clone(), trim.is_editable());
    let position = media.position();
    let pictures = strip.iter().map(|(_, picture)| {
        img(picture.clone())
            .h_full()
            .w(relative(1. / strip.len() as f32))
            .object_fit(ObjectFit::Cover)
    });
    let inner = div()
        .relative()
        .mx(px(HANDLE))
        .h_full()
        .bg(rgb(p.surface_elevated))
        .child(
            canvas(move |bounds, _, _| paint.set(Some(bounds)), |_, (), _, _| ())
                .absolute()
                .inset_0(),
        )
        .child(div().absolute().inset_0().flex().overflow_hidden().children(pictures))
        .child(div().absolute().top_0().left_0().h_full().w(share(from)).bg(cut))
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .h_full()
                .w(share(length.saturating_sub(to)))
                .bg(cut),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left(share(from))
                .w(share(to.saturating_sub(from)))
                .h_full()
                .border_y_2()
                .border_color(rgb(p.accent)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left(share(position * 1000))
                .w(px(2.))
                .h_full()
                .bg(rgb(p.text)),
        )
        .child(handle(trim, Edge::Start, focus[1], p, w, cx))
        .child(handle(trim, Edge::End, focus[2], p, w, cx));
    render::slider(
        div().id("trim-track"),
        position as f64,
        length as f64 / 1000.,
        1000.,
        cx,
        |view, at, cx| {
            if !holds(view) {
                media_view::control(view, Control::Seek(at.round() as u64), cx);
            }
        },
    )
    .track_focus(focus[0])
    .debug_selector(|| "Trim track".into())
    .aria_label(POSITION)
    .aria_disabled(!trim.is_editable())
    .aria_value(precise(position * 1000))
    .aria_keyshortcuts("Space ArrowLeft ArrowRight")
    .relative()
    .w_full()
    .h(px(TRACK))
    .flex_shrink_0()
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |view, event: &MouseDownEvent, w, cx| {
            let Some(trim) = view.trim.as_mut().filter(|_| down) else {
                return;
            };
            let Some(at) = time_at(trim, event.position.x) else {
                return;
            };
            trim.dragging = Some(Grip::Position);
            trim.focus.handle(POSITION, cx).focus(w, cx);
            media_view::control(view, Control::Seek(at / 1000), cx);
            cx.notify();
        }),
    )
    .child(inner)
    .when(focus[0].is_focused(w), |track| {
        track.child(
            div()
                .absolute()
                .inset_0()
                .border_2()
                .border_dashed()
                .border_color(rgb(p.focus)),
        )
    })
    .into_any_element()
}

type Act = fn(&mut Viewer, &mut Window, &mut Context<Viewer>);

struct Button {
    key: &'static str,
    label: &'static str,
    variant: ButtonVariant,
    enabled: bool,
    keys: &'static str,
    act: Act,
}

fn button(
    pool: &mut FocusPool<&'static str>,
    b: Button,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<Viewer>,
) -> AnyElement {
    let owner = cx.entity();
    let focus = pool.handle(b.key, cx);
    let act = b.act;
    action_button(b.key, &focus, b.label, p, w, b.variant, b.enabled, move |w, cx| {
        owner.update(cx, |view, cx| act(view, w, cx));
    })
    .h(p.grow(34.))
    .px(px(12.))
    .flex_shrink_0()
    .whitespace_nowrap()
    .when(!b.keys.is_empty(), |button| button.aria_keyshortcuts(b.keys))
    .into_any_element()
}

const fn quiet(key: &'static str, label: &'static str, act: Act) -> Button {
    Button {
        key,
        label,
        variant: ButtonVariant::Secondary,
        enabled: true,
        keys: "",
        act,
    }
}

fn question(to: Leave, saving: bool) -> (&'static str, &'static str, &'static str) {
    match (saving, to) {
        (true, Leave::Trim) => ("Stop saving this trim?", "Keep saving", "Stop saving"),
        (true, Leave::Window) => ("Stop saving this trim and close?", "Keep saving", "Stop & close"),
        (true, Leave::Open) => (
            "Stop saving this trim and open another file?",
            "Keep saving",
            "Stop & open",
        ),
        (false, Leave::Trim) => ("Discard this trim?", "Keep editing", "Discard trim"),
        (false, Leave::Window) => ("Discard this trim and close?", "Keep editing", "Discard & close"),
        (false, Leave::Open) => (
            "Discard this trim and open another file?",
            "Keep editing",
            "Discard & open",
        ),
    }
}

pub(crate) fn render(view: &mut Viewer, w: &mut Window, cx: &mut Context<Viewer>) -> AnyElement {
    let p = view.palette;
    let (state, picture) = match media(view) {
        Some(media) => (media.state(), media.image()),
        None => return div().into_any_element(),
    };
    let position = media(view).map_or(0, |media| media.position());
    let Some(mut trim) = view.trim.take() else {
        return div().into_any_element();
    };
    if let Some(key) = trim.focus_next.take() {
        trim.focus.handle(key, cx).focus(w, cx);
    }
    let name = view.path.as_deref().and_then(Path::file_name).unwrap_or_default();
    let title = format!("Trim {}", name.to_string_lossy());
    w.set_window_title(&format!("{title} — Viewer"));
    let focus = [POSITION, START, END].map(|key| trim.focus.handle(key, cx));
    let bar = track(view, &trim, [&focus[0], &focus[1], &focus[2]], w, cx);
    let kept = trim
        .range
        .frame(Edge::End)
        .end
        .saturating_sub(trim.range.frame(Edge::Start).start);
    let mono = |text: String| {
        div()
            .font(p.mono.font())
            .text_size(p.mono.px(12.))
            .whitespace_nowrap()
            .child(text)
    };
    let times = div()
        .flex()
        .justify_between()
        .gap(px(12.))
        .child(mono(format!("Start {}", precise(trim.range.time(Edge::Start)))))
        .child(
            mono(format!("Keeps {}", precise(kept)))
                .id("trim-kept")
                .role(Role::Label)
                .aria_label(format!("Keeps {}", precise(kept)))
                .text_color(rgb(p.muted)),
        )
        .child(mono(format!("End {}", precise(trim.range.time(Edge::End)))));
    let mut row = div()
        .id("trim-actions")
        .flex()
        .items_center()
        .gap(px(8.))
        .h(p.grow(40.))
        .flex_shrink_0();
    let mut words = None;
    let mut line = None;
    let mut buttons = Vec::new();
    let saving = trim.saving.is_some();
    if let Some(to) = trim.asking {
        let (asks, stays, goes) = question(to, saving);
        row = row.role(Role::AlertDialog).aria_label(asks);
        words = Some((None, asks.to_owned(), p.text));
        buttons.push(Button {
            variant: ButtonVariant::Primary,
            ..quiet(KEEP, stays, |view, w, cx| answer(view, false, w, cx))
        });
        buttons.push(quiet(LEAVE, goes, |view, w, cx| answer(view, true, w, cx)));
    } else if let Some(saving) = &trim.saving {
        let says = saving.says(kept);
        let share = saving.share(kept);
        row = row.child(
            div()
                .id("trim-progress")
                .role(Role::ProgressIndicator)
                .aria_label("Saving the trimmed video")
                .aria_numeric_value(f64::from((share * 100.).floor()))
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(100.)
                .aria_value(says.clone())
                .w(px(160.))
                .h(px(6.))
                .flex_shrink_0()
                .rounded(px(3.))
                .overflow_hidden()
                .bg(rgb(p.line))
                .child(div().h_full().w(relative(share)).bg(rgb(p.accent))),
        );
        words = Some((Some(Role::Label), says, p.text));
        if !saving.course.goes_through() {
            buttons.push(Button {
                enabled: !saving.course.was_stopped(),
                ..quiet(STOP, CANCEL, |view, _, cx| stop(view, cx))
            });
        }
    } else {
        let playing = !state.paused && !state.ended;
        let play = Button {
            keys: "Space",
            ..quiet(PLAY, if playing { "Pause" } else { "Play" }, |view, _, cx| {
                media_view::toggle(view, cx);
            })
        };
        row = row
            .child(button(&mut trim.focus, play, p, w, cx))
            .child(mono(precise(position * 1000)));
        if let Some(error) = &trim.error {
            line = Some((Role::Alert, error.clone(), p.danger));
        } else if let Some(note) = &trim.left_out {
            line = Some((Role::Status, note.clone(), p.muted));
        }
        let ready = trim.may_save();
        buttons.push(Button {
            keys: "Escape",
            ..quiet(CANCEL, CANCEL, |view, w, cx| try_leave(view, Leave::Trim, w, cx))
        });
        buttons.push(Button {
            enabled: ready,
            ..quiet(REPLACE, REPLACE, |view, w, cx| save(view, true, w, cx))
        });
        buttons.push(Button {
            enabled: ready,
            variant: ButtonVariant::Primary,
            keys: "Control+S",
            ..quiet(SAVE, SAVE, |view, w, cx| save(view, false, w, cx))
        });
    }
    let (role, text, ink) = words.unwrap_or((None, String::new(), p.muted));
    row = row.child(
        div()
            .id("trim-doing")
            .flex_1()
            .min_w_0()
            .text_ellipsis()
            .whitespace_nowrap()
            .text_color(rgb(ink))
            .when_some(role, |d, role| d.role(role).aria_label(text.clone()))
            .child(text),
    );
    for b in buttons {
        row = row.child(button(&mut trim.focus, b, p, w, cx));
    }
    let line = line.map(|(role, text, ink)| {
        div()
            .id("trim-status")
            .debug_selector(|| "Trim status".into())
            .role(role)
            .aria_label(text.clone())
            .w_full()
            .text_color(rgb(ink))
            .child(text)
    });
    view.trim = Some(trim);
    let weak = cx.weak_entity();
    let controls = crowbar_ui::window_controls(p, w, move |w, cx| {
        if weak.update(cx, |view, cx| view.may_close(w, cx)).unwrap_or(true) {
            w.remove_window();
        }
    });
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(rgb(p.canvas))
        .text_color(rgb(p.text))
        .font(p.interface.font())
        .text_size(p.interface.px(13.))
        .key_context("ViewerTrim")
        .track_focus(&view.focus)
        .on_key_down(cx.listener(key))
        .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| drag(view, event, cx)))
        .on_mouse_up(MouseButton::Left, cx.listener(|view, _, _, _| let_go(view)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|view, _, _, _| let_go(view)))
        .child(crowbar_ui::titlebar(
            title,
            controls.focus(&view.window_controls_focus),
            p,
        ))
        .child(
            render::preview_slot()
                .debug_selector(|| "Trim picture".into())
                .children(picture.map(|picture| render::preview_image(picture).debug_selector(|| "Trim image".into()))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(8.))
                .px(px(16.))
                .pt(px(12.))
                .pb(px(8.))
                .bg(rgb(p.surface))
                .child(bar)
                .child(times)
                .children(line)
                .child(row),
        )
        .into_any_element()
}

fn let_go(view: &mut Viewer) {
    if let Some(trim) = &mut view.trim {
        trim.dragging = None;
    }
}
