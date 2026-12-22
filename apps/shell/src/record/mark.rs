// SPDX-License-Identifier: MIT
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::tell;
use crate::{
    chrome::{Bar, recording_width},
    compositor::{AGENT_WORKSPACE, Snapshot},
    model::Model,
    recorder::{Form, Input, Mark, Shown},
    theme::Palette,
    ui::{
        CRAMPED_DISPLAY_BELOW, RECORDING_FLOATING_MARK_LAYER, RECORDING_MARK_LAYER, bar_strip, display_palette, layer,
        layer_display_size, with_margin,
    },
};

const CHIP: f32 = 18.;
const CARD: (f32, f32) = (5., 4.);
const EDGE: f32 = 8.;

/// The recording mark: red, with the time recorded and Stop.
pub(crate) struct MarkView {
    model: Entity<Model>,
    form: Form,
    input: Vec<Bounds<Pixels>>,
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

fn card_size(width: Pixels, p: Palette) -> Size<Pixels> {
    size(width + px(2. * CARD.0 + 2.), p.grow(CHIP) + px(2. * CARD.1 + 2.))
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

/// Draws the mark's new time, and the bar's space again when the time takes another room than
/// `before` did.
pub(super) fn ticked(model: &Entity<Model>, before: Option<Mark>, cx: &mut App) {
    let m = model.read(cx);
    let recording = &m.recording;
    let text = m.palette().text_size();
    let room = |mark: Option<Mark>| mark.map(|mark| [false, true].map(|small| recording_width(mark, small, text)));
    if room(before) != room(recording.flow.mark()) {
        cx.refresh_windows();
        return;
    }
    for shown in recording.marks.clone() {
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
            p.grow(crate::ui::BAR_HEIGHT).into(),
            Some(-1.),
            KeyboardInteractivity::None,
        ),
        Form::Floating => {
            let card = card_size(px(recording_width(mark, false, p.text_size())), p);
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
        w.observe_window_display(|w, _| w.refresh()).detach();
        cx.new(|_| MarkView {
            model: owner,
            form,
            input: Vec::new(),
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

    fn stop(small: bool, ink: u32, fill: u32, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let hover = crowbar_theme::mix(fill, ink, 0.16);
        div()
            .id("recording-stop")
            .debug_selector(|| "Stop recording".into())
            .role(Role::Button)
            .aria_label("Stop recording")
            .aria_keyshortcuts("Meta+Print")
            .flex_none()
            .h_full()
            .when(small, |d| d.w(p.grow(22.)))
            .when(!small, |d| d.px(px(7.)))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(hover)))
            .child(div().flex_none().size(px(7.)).rounded(px(1.5)).bg(rgb(ink)))
            .when(!small, |d| d.child("Stop"))
            .on_click(cx.listener(|view, event: &ClickEvent, _, cx| {
                if event.click_count() <= 1 {
                    let model = view.model.clone();
                    cx.defer(move |cx| tell(&model, Input::Stop, cx));
                }
            }))
    }

    fn chip(&self, mark: Mark, width: f32, small: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let red = crowbar_theme::ensure_contrast(p.danger(), p.canvas, 4.5);
        let busy = !matches!(mark, Mark::Recording(_));
        let (fill, ink) = if busy { (p.surface, p.text) } else { (red, p.canvas) };
        let (words, name): (SharedString, SharedString) = match mark {
            Mark::Recording(seconds) => {
                let time = clock(seconds);
                (time.clone().into(), format!("Recording, {time}").into())
            }
            Mark::Starting => ("Starting…".into(), "Recording is starting".into()),
            Mark::Saving => ("Saving…".into(), "Saving the recording".into()),
        };
        let dot = div()
            .flex_none()
            .size(px(7.))
            .rounded_full()
            .when(busy, |d| d.border_2().border_color(rgb(red)))
            .when(!busy, |d| d.bg(rgb(ink)));
        let face = if busy { p.interface } else { p.mono };
        let state = div()
            .id("recording-state")
            .role(if busy { Role::Status } else { Role::Timer })
            .aria_label(name)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .font(face.font())
            .font_weight(FontWeight::SEMIBOLD)
            .child(dot)
            .child(div().whitespace_nowrap().child(words));
        let stops = mark.can_stop() && !(small && mark == Mark::Starting);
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
            .when(busy, |d| d.border_1().border_color(rgb(red)))
            .font(p.interface.font())
            .text_size(p.interface.px(10.5))
            .line_height(p.interface.line(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(state)
            .when(stops, |d| d.child(Self::stop(small, ink, fill, p, cx)))
    }

    fn card(&self, mark: Mark, width: f32, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .px(px(CARD.0))
            .py(px(CARD.1))
            .rounded(px(8.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .child(self.chip(mark, width, false, p, cx))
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
        let p = display_palette(m.palette(), across.into());
        let width = recording_width(mark, false, p.text_size());
        let card = card_size(px(width), p);
        if self.form == Form::Floating {
            fit(w, card, cx);
            return self.card(mark, width, p, cx);
        }
        let by_bar = m.recording.by_bar;
        if let Some(slot) = Bar::recording_slot(m, across) {
            let bounds = Bounds::new(point(px(slot.left), px(0.)), size(px(slot.width), slot.height));
            fit(w, size(across, slot.height), cx);
            self.take_input(bounds, w);
            return div().size_full().relative().child(
                div()
                    .absolute()
                    .left(bounds.origin.x)
                    .top_0()
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .flex()
                    .items_center()
                    .child(self.chip(mark, slot.width, slot.small, p, cx)),
            );
        }
        let top = px(if by_bar {
            bar_strip(p.text_size(), across.into())
        } else {
            0.
        } + EDGE);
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
