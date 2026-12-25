// SPDX-License-Identifier: MIT
use crowbar_ui::Icon;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{camera, menu_is_open, tell, toggle_menu};
use crate::{
    chrome::{Bar, MarkRoom, recording_width},
    compositor::{AGENT_WORKSPACE, Snapshot},
    model::Model,
    recorder::{Form, Input, Mark, Run, Shown},
    theme::Palette,
    ui::{
        CRAMPED_DISPLAY_BELOW, RECORDING_FLOATING_MARK_LAYER, RECORDING_MARK_LAYER, bar_strip, display_palette, layer,
        layer_display_size, once_shown, with_margin,
    },
};

const CAMERA_ON: &str = ", camera on";
const CHIP: f32 = 18.;
const CARD: (f32, f32) = (5., 4.);
const EDGE: f32 = 8.;
const SMALL_STOP: f32 = 22.;
/// The least a pointer target measures each way.
const TARGET: f32 = 24.;

/// How far up and how high a pointer reaches Stop, past the pill.
#[derive(Clone, Copy)]
struct Reach {
    above: Pixels,
    height: Pixels,
}

/// The recording mark: red, with the time recorded and Stop.
pub(crate) struct MarkView {
    model: Entity<Model>,
    form: Form,
    input: Vec<Bounds<Pixels>>,
    /// How wide its display was when it was last drawn, and at which scale.
    display: Option<(Pixels, u32)>,
}

pub(super) fn clock(seconds: u64) -> String {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    if minutes < 60 {
        format!("{minutes:02}:{seconds:02}")
    } else {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    }
}

/// The forms that keep a mark in sight on `output`, or on whichever display it is on when that is
/// not known. Fulcrum shows the floating mark only over a fullscreen window of the workspace its
/// display shows, which is an Agent's while the person visits it there. The snapshot places a visit
/// by the windows in it, so an empty one leaves the display unknown.
fn forms(snapshot: &Snapshot, output: Option<&str>) -> &'static [Form] {
    let visited = snapshot
        .clients
        .iter()
        .find(|client| client.workspace.id == AGENT_WORKSPACE && !client.output.is_empty())
        .map(|client| client.output.as_str());
    let covered = |workspace| {
        snapshot.clients.iter().any(|client| {
            client.fullscreen
                && !client.minimized
                && client.workspace.id == workspace
                && output.map_or(!client.output.is_empty(), |output| client.output == output)
        })
    };
    let (certain, covered) = match (output, visited) {
        (None, _) => (false, covered(snapshot.workspace) || covered(AGENT_WORKSPACE)),
        (Some(output), Some(visited)) if output == visited => (true, covered(AGENT_WORKSPACE)),
        (Some(_), Some(_)) => (true, covered(snapshot.workspace)),
        (Some(_), None) => (snapshot.visiting.is_none(), covered(snapshot.workspace)),
    };
    match (covered, certain) {
        (false, _) => &[Form::Desktop],
        (true, true) => &[Form::Floating],
        (true, false) => &[Form::Desktop, Form::Floating],
    }
}

/// What the mark says of a recording that runs, to who cannot see it.
fn told(time: &str, run: Option<Run>, thread: Option<&str>, watches: bool) -> String {
    let state = if run.is_some_and(|run| run.paused) {
        "Recording paused"
    } else {
        "Recording"
    };
    let microphone = if run.is_some_and(Run::listens) {
        ", microphone on"
    } else {
        ""
    };
    let thread = thread.map_or_else(String::new, |title| format!(" by the Agent for {title}"));
    let camera = if watches { CAMERA_ON } else { "" };
    format!("{state}{thread}, {time}{microphone}{camera}")
}

/// The most the mark says where the bar does not hold it.
fn widest(m: &Model) -> MarkRoom {
    if m.recording.flow.thread().is_some() {
        MarkRoom::Named
    } else {
        MarkRoom::Whole
    }
}

/// How wide the pill is on a display this wide, outside the bar.
fn card_width(m: &Model, mark: Mark, across: Pixels, p: Palette) -> f32 {
    let around = 2. * (CARD.0 + 1. + EDGE);
    let both = m.recording.flow.has_both_signs();
    recording_width(mark, both, widest(m), p.text_size())
        .min(f32::from(across) - around)
        .max(whole_width(m, mark, p))
}

fn card_size(width: Pixels, p: Palette) -> Size<Pixels> {
    size(width + px(2. * CARD.0 + 2.), p.grow(CHIP) + px(2. * CARD.1 + 2.))
}

fn whole_width(m: &Model, mark: Mark, p: Palette) -> f32 {
    recording_width(mark, m.recording.flow.has_both_signs(), MarkRoom::Whole, p.text_size())
}

/// Where the mark is drawn, on a display this wide.
pub(super) fn bounds(m: &Model, form: Form, across: Pixels, p: Palette) -> Bounds<Pixels> {
    let mark = m.recording.flow.mark().unwrap_or(Mark::Recording(0));
    let card = card_size(px(card_width(m, mark, across, p)), p);
    let slot = Bar::recording_slot(m, across).filter(|_| form == Form::Desktop);
    if let Some(slot) = slot {
        return Bounds::new(point(px(slot.left), px(0.)), size(px(slot.width), slot.height));
    }
    let by_bar = m.recording.by_bar && form == Form::Desktop;
    let top = if by_bar {
        px(bar_strip(p, across.into()))
    } else {
        px(0.)
    };
    Bounds::new(point((across - card.width) / 2., top + px(EDGE)), card)
}

/// Opens, replaces or closes the mark's windows, and draws them again.
pub(super) fn sync(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    let recording = &m.recording;
    let place = recording.place.as_ref();
    let display = place.and_then(|place| place.display);
    let mark = recording
        .flow
        .mark()
        .filter(|_| recording.finding.is_none() && !recording.flow.is_locked());
    let wanted = if mark.is_some() {
        let output = place.filter(|place| place.display.is_some() && !place.output.is_empty());
        forms(&m.snapshot, output.map(|place| place.output.as_str()))
    } else {
        &[]
    };
    let shown = model.update(cx, |m, _| std::mem::take(&mut m.recording.marks));
    let (mut marks, gone): (Vec<_>, Vec<_>) = shown.into_iter().partition(|shown| {
        wanted.contains(&shown.form)
            && shown.display == display
            && shown.window.update(cx, |_, w, _| w.refresh()).is_ok()
    });
    for shown in gone {
        let _ = shown.window.update(cx, |_, w, _| w.remove_window());
        log::info!("SHELL recording mark=false form={:?}", shown.form);
    }
    for &form in wanted {
        let Some(mark) = mark.filter(|_| marks.iter().all(|shown| shown.form != form)) else {
            continue;
        };
        match open(model, mark, form, display, cx) {
            Ok(window) => {
                log::info!("SHELL recording mark=true form={form:?}");
                marks.push(Shown {
                    window: window.into(),
                    form,
                    display,
                });
            }
            Err(error) => log::error!("Opening the recording mark: {error}"),
        }
    }
    model.update(cx, |m, _| m.recording.marks = marks);
}

/// Draws the mark's new time.
pub(super) fn refresh(model: &Entity<Model>, cx: &mut App) {
    for shown in model.read(cx).recording.marks.clone() {
        let _ = shown.window.update(cx, |_, w, _| w.refresh());
    }
}

fn open(
    model: &Entity<Model>,
    mark: Mark,
    form: Form,
    display: Option<DisplayId>,
    cx: &mut App,
) -> anyhow::Result<WindowHandle<MarkView>> {
    let p = model.read(cx).palette();
    let mut options = match form {
        Form::Desktop => layer(
            RECORDING_MARK_LAYER,
            Layer::Top,
            Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            0.,
            p.grow(p.style.bar_height.into()).into(),
            Some(-1.),
            KeyboardInteractivity::None,
        ),
        Form::Floating => {
            let card = card_size(px(whole_width(model.read(cx), mark, p)), p);
            with_margin(
                layer(
                    RECORDING_FLOATING_MARK_LAYER,
                    Layer::Overlay,
                    Anchor::TOP,
                    card.width.into(),
                    card.height.into(),
                    Some(-1.),
                    KeyboardInteractivity::None,
                ),
                (px(EDGE), px(0.), px(0.), px(0.)),
            )
        }
    };
    options.display_id = display;
    options.focus = false;
    let owner = model.clone();
    cx.open_window(options, move |w, cx| {
        if form == Form::Desktop {
            w.set_input_region(Some(&[]));
        }
        let changed = owner.clone();
        w.observe_window_display(move |w, cx| {
            w.refresh();
            let model = changed.clone();
            cx.defer(move |cx| camera::measure_again(&model, cx));
        })
        .detach();
        cx.new(|_| MarkView {
            model: owner,
            form,
            input: Vec::new(),
            display: None,
        })
    })
}

impl MarkView {
    #[cfg(test)]
    pub(super) fn input(&self) -> &[Bounds<Pixels>] {
        &self.input
    }

    fn take_input(&mut self, region: Bounds<Pixels>, w: &Window) {
        if self.input != [region] {
            self.input = vec![region];
            w.set_input_region(Some(&self.input));
        }
    }

    /// Stop, whose target may reach past the pill it is drawn as.
    fn stop(
        small: bool,
        (ink, fill): (u32, u32),
        drawn: Pixels,
        reach: Reach,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hover = crowbar_theme::mix(fill, ink, 0.16);
        let pill = div()
            .debug_selector(|| "Stop pill".into())
            .flex_none()
            .h(drawn)
            .when(small, |d| d.w(p.grow(SMALL_STOP)))
            .when(!small, |d| d.px(px(7.)))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .rounded(px(4.))
            .group_hover("recording-stop", move |s| s.bg(rgb(hover)))
            .child(div().flex_none().size(px(7.)).rounded(px(1.5)).bg(rgb(ink)))
            .when(!small, |d| d.child("Stop"));
        div()
            .id("recording-stop")
            .group("recording-stop")
            .debug_selector(|| "Stop recording".into())
            .role(Role::Button)
            .aria_label("Stop recording")
            .aria_keyshortcuts("Meta+Print")
            .flex_none()
            .self_start()
            .h(reach.height)
            .mt(-reach.above)
            .pt(reach.above)
            .min_w(px(TARGET))
            .flex()
            .items_start()
            .justify_end()
            .cursor_pointer()
            .child(pill)
            .on_click(cx.listener(|view, event: &ClickEvent, _, cx| {
                if event.click_count() <= 1 {
                    let model = view.model.clone();
                    cx.defer(move |cx| tell(&model, Input::Stop, cx));
                }
            }))
    }

    /// The pill, whose Stop reaches a pointer in `reach`.
    fn chip(
        &self,
        mark: Mark,
        width: f32,
        room: MarkRoom,
        reach: Reach,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let m = self.model.read(cx);
        let small = room == MarkRoom::Small;
        let run = m.recording.flow.run();
        let thread = m.recorded_thread();
        let open = menu_is_open(m);
        let paused = run.is_some_and(|run| run.paused);
        let watches = m.recording.flow.watches();
        let red = crowbar_theme::ensure_contrast(p.danger(), p.canvas, 4.5);
        let busy = !matches!(mark, Mark::Recording(_));
        let plain = busy || paused;
        let (fill, ink) = if plain { (p.surface, p.text) } else { (red, p.canvas) };
        let named = |doing: &str| format!("{doing}{}", if watches { CAMERA_ON } else { "" }).into();
        let (words, name): (SharedString, SharedString) = match mark {
            Mark::Recording(seconds) => {
                let time = clock(seconds);
                (time.clone().into(), told(&time, run, thread.as_deref(), watches).into())
            }
            Mark::Ready => ("Camera on".into(), "The camera is on for the recording".into()),
            Mark::Starting => (
                "Starting…".into(),
                thread.as_ref().map_or_else(
                    || named("Recording is starting"),
                    |title| format!("The Agent's recording for {title} is starting").into(),
                ),
            ),
            Mark::Saving => (
                "Saving…".into(),
                thread.as_ref().map_or_else(
                    || named("Saving the recording"),
                    |title| format!("Saving the Agent's recording for {title}").into(),
                ),
            ),
        };
        let listens = m.recording.flow.listens();
        let sign = if paused || watches || listens {
            let signs = [
                (paused, "Pause sign", Icon::Pause),
                (watches, "Camera sign", Icon::Camera),
                (listens, "Microphone sign", Icon::Microphone),
            ];
            div()
                .flex_none()
                .flex()
                .gap(px(2.))
                .children(
                    signs
                        .into_iter()
                        .filter(|(shows, ..)| *shows)
                        .map(|(_, name, icon)| div().debug_selector(|| name.into()).child(p.icon(icon, ink, 10.))),
                )
                .into_any_element()
        } else {
            div()
                .debug_selector(|| "Recording dot".into())
                .flex_none()
                .size(px(7.))
                .rounded_full()
                .when(busy, |d| d.border_2().border_color(rgb(red)))
                .when(!busy, |d| d.bg(rgb(ink)))
                .into_any_element()
        };
        let face = if busy { p.interface } else { p.mono };
        let stops = mark.can_stop() && !(small && mark == Mark::Starting);
        let lent = if small && stops {
            (px(TARGET) - p.grow(SMALL_STOP)).max(px(0.))
        } else {
            px(0.)
        };
        let border = px(if plain { 1. } else { 0. });
        let reach = Reach {
            above: reach.above + border,
            ..reach
        };
        let state = div()
            .id("recording-state")
            .debug_selector(|| "Recording state".into())
            .role(if busy { Role::Status } else { Role::Button })
            .aria_label(name)
            .when(!busy, |d| {
                d.aria_expanded(open)
                    .aria_keyshortcuts("Meta+Shift+Print")
                    .self_start()
                    .h(reach.height)
                    .mt(-reach.above)
                    .pt(reach.above)
                    .pb((reach.height - reach.above - (p.grow(CHIP) - 2. * border)).max(px(0.)))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(rgb(crowbar_theme::mix(ink, fill, 0.2))))
                    .on_click(cx.listener(|view, event: &ClickEvent, _, cx| {
                        if event.click_count() <= 1 {
                            let model = view.model.clone();
                            cx.defer(move |cx| toggle_menu(&model, cx));
                        }
                    }))
            })
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .font(face.font())
            .font_weight(FontWeight::SEMIBOLD)
            .child(sign)
            .pl(lent)
            .children(thread.filter(|_| room == MarkRoom::Named).map(|title| {
                div()
                    .debug_selector(|| "Recording thread".into())
                    .min_w_0()
                    .truncate()
                    .font(p.interface.font())
                    .child(title)
            }))
            .child(
                div()
                    .debug_selector(|| "Recorded time".into())
                    .flex_none()
                    .whitespace_nowrap()
                    .child(words),
            );
        let drawn = p.grow(CHIP) - 2. * border;
        div()
            .id("recording-mark")
            .debug_selector(|| "Recording mark".into())
            .role(Role::Group)
            .aria_label("Screen recording")
            .w(px(width))
            .h(p.grow(CHIP))
            .flex()
            .items_center()
            .rounded(px(4.))
            .bg(rgb(fill))
            .text_color(rgb(ink))
            .when(plain, |d| d.border_1().border_color(rgb(red)))
            .font(p.interface.font())
            .text_size(p.interface.px(10.5))
            .line_height(p.interface.line(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(state)
            .when(stops, |d| d.child(Self::stop(small, (ink, fill), drawn, reach, p, cx)))
    }

    fn card(&self, mark: Mark, width: f32, p: Palette, cx: &mut Context<Self>) -> Div {
        let height = p.grow(CHIP).max(px(TARGET));
        let reach = Reach {
            above: (height - p.grow(CHIP)) / 2.,
            height,
        };
        div()
            .px(px(CARD.0))
            .py(px(CARD.1))
            .rounded(px(8.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .child(self.chip(mark, width, widest(self.model.read(cx)), reach, p, cx))
    }
}

fn fit(w: &Window, wanted: Size<Pixels>, cx: &mut Context<MarkView>) {
    let have = w.viewport_size();
    if (have.width - wanted.width).abs() >= px(1.) || (have.height - wanted.height).abs() >= px(1.) {
        cx.defer_in(w, move |_, w, _| w.resize(wanted));
    }
}

impl Render for MarkView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let Some(mark) = m.recording.flow.mark() else {
            return div();
        };
        let viewport = w.viewport_size();
        let across = match self.form {
            Form::Desktop => viewport.width,
            Form::Floating => layer_display_size(w, cx).map_or(px(CRAMPED_DISPLAY_BELOW), |size| size.width),
        };
        if across < px(1.) {
            return div();
        }
        if m.recording.flow.watches()
            && let Some(opening) = m.recording.camera.unsigned
        {
            let model = self.model.clone();
            once_shown(w, move |cx| camera::signed(&model, opening, cx));
        }
        let display = Some((across, w.scale_factor().to_bits()));
        let before = std::mem::replace(&mut self.display, display);
        if before.is_some() && before != display {
            let model = self.model.clone();
            cx.defer(move |cx| camera::measure_again(&model, cx));
        }
        let m = self.model.read(cx);
        let p = display_palette(m.palette(), across.into());
        let width = card_width(m, mark, across, p);
        let card = card_size(px(width), p);
        if self.form == Form::Floating {
            fit(w, card, cx);
            return self.card(mark, width, p, cx);
        }
        let by_bar = m.recording.by_bar;
        let strip = px(bar_strip(p, across.into()));
        if let Some(slot) = Bar::recording_slot(m, across) {
            let reach = Reach {
                above: (slot.height - p.grow(CHIP)) / 2.,
                height: strip.max(px(TARGET)),
            };
            let bounds = Bounds::new(point(px(slot.left), px(0.)), size(px(slot.width), reach.height));
            fit(w, size(across, reach.height), cx);
            self.take_input(bounds, w);
            return div().size_full().relative().child(
                div()
                    .absolute()
                    .left(bounds.origin.x)
                    .top_0()
                    .w(bounds.size.width)
                    .h(slot.height)
                    .flex()
                    .items_center()
                    .child(self.chip(mark, slot.width, slot.room, reach, p, cx)),
            );
        }
        let top = if by_bar { strip } else { px(0.) } + px(EDGE);
        let bounds = Bounds::new(point((across - card.width) / 2., top), card);
        fit(w, size(across, top + card.height), cx);
        self.take_input(bounds, w);
        div().size_full().relative().child(
            div()
                .absolute()
                .left(bounds.origin.x)
                .top(top)
                .child(self.card(mark, width, p, cx)),
        )
    }
}
