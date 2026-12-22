// SPDX-License-Identifier: MIT
use std::time::Duration;

use anyhow::Result;
use crowbar_ui::Icon;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::tell;
use crate::{
    capture_ui::{button, fresh},
    model::{ActivePopover, Model, Popover, clear_active_popover_if},
    recorder::{Area, Input, Layer as Step},
    theme::Palette,
    ui::{RECORDING_COUNTDOWN_LAYER, bar_strip, display_palette, layer, palette_keycap, with_margin},
};

const SECONDS: u8 = 3;
/// How long the recording waits for the camera once the count is over.
const CAMERA: Duration = Duration::from_secs(5);
const SOON: &str = "Recording soon";
const WAITING: &str = "Waiting for the camera";
const WIDTH: f32 = 336.;
const NARROW: f32 = 156.;
const HEIGHT: f32 = 56.;
/// The line a narrow card has for a recording with a camera.
const LINE: f32 = 20.;
const GAP: f32 = 12.;

/// Counts down to a recording, and says so in a card beside what will be recorded.
pub(crate) struct Countdown {
    model: Entity<Model>,
    left: u8,
    narrow: bool,
    /// Whether the recording was to have a camera as the count began.
    camera: bool,
    focus: FocusHandle,
    _counting: Task<()>,
}

fn is_narrow(display: Size<Pixels>, p: Palette) -> bool {
    display.width < p.grow(WIDTH) + px(2. * GAP)
}

fn card_size(display: Size<Pixels>, camera: bool, p: Palette) -> Size<Pixels> {
    let (width, line) = if is_narrow(display, p) {
        (NARROW, if camera { LINE } else { 0. })
    } else {
        (WIDTH, 0.)
    };
    size(p.grow(width), p.grow(HEIGHT + line))
        .min(&display)
        .max(&size(px(1.), px(1.)))
}

/// Where a card goes: below, above or beside what is recorded where there is room, and otherwise
/// in the middle of it. It stays on the display, under the bar's strip.
pub(super) fn place(area: Area, card: Size<Pixels>, bar: Pixels) -> Point<Pixels> {
    let display = area.display;
    let most = point(display.width - card.width, display.height - card.height).max(&Point::default());
    let least = point(px(0.), bar).min(&most);
    let whole = Bounds::new(Point::default(), display);
    let recorded = area.recorded.unwrap_or(whole);
    let middle = recorded.center() - point(card.width / 2., card.height / 2.);
    let gap = px(GAP);
    let clear = [
        point(middle.x, recorded.bottom() + gap),
        point(middle.x, recorded.top() - gap - card.height),
        point(recorded.right() + gap, middle.y),
        point(recorded.left() - gap - card.width, middle.y),
    ]
    .into_iter()
    .map(|at| at.clamp(&least, &most))
    .find(|at| !Bounds::new(*at, card).intersects(&recorded));
    clear.unwrap_or_else(|| middle.clamp(&least, &most))
}

pub(super) fn open(model: &Entity<Model>, cx: &mut App) -> Result<()> {
    let m = model.read(cx);
    let (chosen, area) = m.recording.chosen.clone().unzip();
    let display = chosen.and_then(|chosen| chosen.display);
    let area = area.unwrap_or(Area {
        display: size(px(1280.), px(800.)),
        recorded: None,
    });
    let p = display_palette(m.palette(), area.display.width.into());
    let camera = m.recording.flow.camera().is_some();
    let card = card_size(area.display, camera, p);
    let at = place(area, card, px(bar_strip(p.text_size(), area.display.width.into())));
    let owner = model.clone();
    let mut options = with_margin(
        layer(
            RECORDING_COUNTDOWN_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::LEFT,
            card.width.into(),
            card.height.into(),
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        (at.y, px(0.), px(0.), at.x),
    );
    options.display_id = display;
    let view = cx.open_window(options, move |w, cx| {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        cx.new(|cx| {
            cx.on_release(|view: &mut Countdown, cx| view.leave(Input::Gone(Step::Countdown), cx))
                .detach();
            Countdown {
                model: owner,
                left: SECONDS,
                narrow: is_narrow(area.display, p),
                camera,
                focus,
                _counting: cx.spawn(count),
            }
        })
    })?;
    model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(view)));
    log::info!("SHELL recording countdown=true");
    Ok(())
}

async fn count(view: WeakEntity<Countdown>, cx: &mut AsyncApp) {
    for left in (0..SECONDS).rev() {
        cx.background_executor().timer(Duration::from_secs(1)).await;
        let counted = view.update(cx, |view, cx| {
            view.left = left;
            if left == 0 {
                view.leave(Input::CountedDown, cx);
            }
            cx.notify();
        });
        if counted.is_err() {
            return;
        }
    }
    cx.background_executor().timer(CAMERA).await;
    let _ = view.update(cx, |view, cx| view.leave(Input::Begin, cx));
}

impl Countdown {
    /// Stops the count where it is.
    #[cfg(feature = "gallery")]
    pub(crate) fn hold(&mut self) {
        self._counting = Task::ready(());
    }

    fn leave(&self, input: Input, cx: &mut App) {
        let model = self.model.clone();
        cx.defer(move |cx| tell(&model, input, cx));
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.is_held || event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "enter" => self.leave(Input::Begin, cx),
            "escape" => self.leave(Input::Gone(Step::Countdown), cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Popover for Countdown {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
        log::info!("SHELL recording countdown=false");
    }
}

impl Render for Countdown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let width = m
            .recording
            .chosen
            .as_ref()
            .map_or(WIDTH, |(_, area)| area.display.width.into());
        let p = display_palette(m.palette(), width);
        let narrow = self.narrow;
        let waits = m.recording.flow.waits_for_the_camera();
        let red = crowbar_theme::ensure_contrast(p.danger(), p.canvas, 4.5);
        let start = || {
            cx.listener(|view, event, _, cx| {
                if fresh(event) {
                    view.leave(Input::Begin, cx);
                }
            })
        };
        let number = div()
            .id("recording-countdown")
            .debug_selector(|| "Seconds left".into())
            .role(Role::Timer)
            .aria_label(if waits {
                WAITING.to_owned()
            } else {
                format!("Recording starts in {}", self.left)
            })
            .flex_none()
            .w(p.grow(26.))
            .flex()
            .justify_center()
            .font(p.mono.font())
            .text_size(p.mono.px(28.))
            .line_height(p.mono.line(32.))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(red))
            .map(|d| {
                if waits {
                    d.child(p.icon(Icon::Camera, red, 24.))
                } else {
                    d.child(self.left.to_string())
                }
            });
        let skip = div()
            .id("recording-start-now")
            .debug_selector(|| "Start recording now".into())
            .role(Role::Button)
            .aria_label("Start recording now")
            .aria_keyshortcuts("Enter")
            .flex()
            .items_center()
            .cursor_pointer()
            .on_click(start());
        let cancel = button("recording-cancel", "Cancel recording", p, false)
            .aria_keyshortcuts("Escape")
            .on_click(cx.listener(|view, event, _, cx| {
                if fresh(event) {
                    view.leave(Input::Gone(Step::Countdown), cx);
                }
            }));
        let card = div()
            .id("countdown")
            .role(Role::Group)
            .aria_label("Recording countdown")
            .key_context("RecordingCountdown")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .items_center()
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .rounded(px(12.))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .text_color(rgb(p.text));
        if narrow {
            let row = |name: &'static str, word: &'static str| {
                [
                    div().flex_none().w(p.grow(44.)).flex().child(key(name, p)),
                    said(word).font_weight(p.interface.emphasis()),
                ]
            };
            let keys = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .py(px(3.))
                .flex()
                .flex_col()
                .child(skip.flex_1().min_h_0().gap(px(6.)).children(row("Enter", "Start")))
                .child(
                    cancel
                        .flex_1()
                        .min_h_0()
                        .px_0()
                        .justify_start()
                        .children(row("Esc", "Cancel")),
                );
            let count = div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .pl(px(10.))
                .pr(px(4.))
                .gap(px(10.))
                .child(number.h_full().items_center().cursor_pointer().on_click(start()))
                .child(keys);
            let line = self.camera.then(|| {
                div()
                    .w_full()
                    .h(p.grow(LINE))
                    .pt(px(3.))
                    .flex()
                    .justify_center()
                    .overflow_hidden()
                    .child(said(if waits { WAITING } else { SOON }))
                    .text_size(p.interface.px(11.))
                    .line_height(p.interface.line(15.))
                    .text_color(rgb(p.muted))
            });
            return card.flex_col().children(line).child(count);
        }
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .truncate()
                    .line_height(p.interface.line(17.))
                    .font_weight(p.interface.emphasis())
                    .child(said(if waits { WAITING } else { SOON })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(p.interface.px(12.))
                    .line_height(p.interface.line(16.))
                    .text_color(rgb(p.muted))
                    .child(key("Enter", p))
                    .child(said("or click to start")),
            );
        card.pr(px(12.))
            .child(
                skip.flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(12.))
                    .pl(px(14.))
                    .child(number)
                    .child(words),
            )
            .child(cancel.child(said("Cancel")).child(key("Esc", p)))
    }
}

fn key(name: &'static str, p: Palette) -> Div {
    palette_keycap(name, p)
        .debug_selector(|| format!("{name} key"))
        .flex_none()
        .whitespace_nowrap()
}

fn said(words: &'static str) -> Div {
    div()
        .debug_selector(|| words.to_owned())
        .flex_none()
        .whitespace_nowrap()
        .child(words)
}
