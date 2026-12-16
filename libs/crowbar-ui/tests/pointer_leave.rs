//! `patches/gpui-pre-0.3.15-pointer-leave.patch`: a control's hover and its
//! tooltip go when the pointer leaves the control, however it leaves (#615).
//!
//! A mouse usually moves across the window before it leaves, so GPUI sees the
//! pointer off the control first. An absolute pointer, like a VM's tablet,
//! can jump from on the control to another window: the window then hears
//! `wl_pointer.leave` with no motion before it, which GPUI gives as
//! `MouseExited`. The dock's label is an `on_hover` and the YOLO mode switch
//! in the Agent's surface a `tooltip`, so each is tried both ways.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{
    AppContext, Context, FileDropEvent, InteractiveElement, IntoElement, Modifiers, MouseExitEvent, ParentElement,
    Pixels, Point, Render, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div, px,
};

/// More than GPUI waits before it shows a tooltip.
const TOOLTIP_DELAY: Duration = Duration::from_secs(1);

const AT_HOVER_CONTROL: Point<Pixels> = Point { x: px(10.), y: px(10.) };
const AT_TOOLTIP_CONTROL: Point<Pixels> = Point {
    x: px(110.),
    y: px(10.),
};
const AT_NEITHER: Point<Pixels> = Point {
    x: px(60.),
    y: px(150.),
};

/// What the window shows of the two controls, as the test sees it.
#[derive(Clone, Default)]
struct Seen {
    hovered: Rc<Cell<bool>>,
    tip_drawn: Rc<Cell<bool>>,
}

struct Controls(Seen);

struct Tip(Rc<Cell<bool>>);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.set(true);
        div().w(px(40.)).h(px(16.)).child("Tip")
    }
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hovered = self.0.hovered.clone();
        let tip_drawn = self.0.tip_drawn.clone();
        div()
            .size_full()
            .child(
                div()
                    .id("hover")
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .size(px(50.))
                    .on_hover(move |entered, _, _| hovered.set(*entered)),
            )
            .child(
                div()
                    .id("tooltip")
                    .absolute()
                    .left(px(100.))
                    .top(px(0.))
                    .size(px(50.))
                    .tooltip(move |_, cx| cx.new(|_| Tip(tip_drawn.clone())).into()),
            )
    }
}

fn open(cx: &mut TestAppContext) -> (Seen, &mut VisualTestContext) {
    let seen = Seen::default();
    let (_, cx) = cx.add_window_view({
        let seen = seen.clone();
        |_, _| Controls(seen)
    });
    frame(cx);
    (seen, cx)
}

/// Draws a frame, as the window does after anything changed.
fn frame(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

fn move_to(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    frame(cx);
}

/// The compositor's `wl_pointer.leave`, with no motion before it.
fn leave(cx: &mut VisualTestContext, from: Point<Pixels>) {
    cx.simulate_event(MouseExitEvent {
        position: from,
        pressed_button: None,
        modifiers: Modifiers::none(),
    });
    frame(cx);
}

fn frame_draws_tip(seen: &Seen, cx: &mut VisualTestContext) -> bool {
    seen.tip_drawn.set(false);
    cx.update(|window, _| window.refresh());
    frame(cx);
    seen.tip_drawn.get()
}

fn show_tip(seen: &Seen, cx: &mut VisualTestContext) {
    move_to(cx, AT_TOOLTIP_CONTROL);
    cx.executor().advance_clock(TOOLTIP_DELAY);
    cx.run_until_parked();
    frame(cx);
    assert!(frame_draws_tip(seen, cx), "the tooltip did not show under the pointer");
}

#[gpui::test]
fn hover_goes_when_the_pointer_moves_off_the_control(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    move_to(cx, AT_HOVER_CONTROL);
    assert!(seen.hovered.get());
    move_to(cx, AT_NEITHER);
    assert!(!seen.hovered.get());
}

#[gpui::test]
fn hover_goes_when_the_pointer_leaves_the_window_from_the_control(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    move_to(cx, AT_HOVER_CONTROL);
    assert!(seen.hovered.get());
    leave(cx, AT_HOVER_CONTROL);
    assert!(!seen.hovered.get(), "the hover came back after the pointer left");
    frame(cx);
    assert!(
        !seen.hovered.get(),
        "the hover came back a frame after the pointer left"
    );
}

#[gpui::test]
fn a_drag_ending_elsewhere_does_not_bring_the_hover_back(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    move_to(cx, AT_HOVER_CONTROL);
    leave(cx, AT_HOVER_CONTROL);
    cx.simulate_event(FileDropEvent::Ended);
    frame(cx);
    assert!(
        !seen.hovered.get(),
        "the hover came back when a drag ended outside the window"
    );
}

#[gpui::test]
fn tooltip_goes_when_the_pointer_moves_off_the_control(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    show_tip(&seen, cx);
    move_to(cx, AT_NEITHER);
    assert!(!frame_draws_tip(&seen, cx));
}

#[gpui::test]
fn tooltip_goes_when_the_pointer_leaves_the_window_from_the_control(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    show_tip(&seen, cx);
    leave(cx, AT_TOOLTIP_CONTROL);
    assert!(!frame_draws_tip(&seen, cx), "the tooltip stayed after the pointer left");
}

#[gpui::test]
fn a_tooltip_waiting_to_show_does_not_show_after_the_pointer_left(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    move_to(cx, AT_TOOLTIP_CONTROL);
    leave(cx, AT_TOOLTIP_CONTROL);
    cx.executor().advance_clock(TOOLTIP_DELAY);
    cx.run_until_parked();
    assert!(!frame_draws_tip(&seen, cx), "the tooltip showed after the pointer left");
}

#[gpui::test]
fn hover_and_tooltip_come_back_when_the_pointer_comes_back(cx: &mut TestAppContext) {
    let (seen, cx) = open(cx);
    move_to(cx, AT_HOVER_CONTROL);
    leave(cx, AT_HOVER_CONTROL);
    // GPUI's Wayland window gives the pointer's entry as a move.
    move_to(cx, AT_HOVER_CONTROL);
    assert!(seen.hovered.get());
    leave(cx, AT_HOVER_CONTROL);
    show_tip(&seen, cx);
}

#[gpui::test]
fn an_external_drop_after_typing_needs_no_mouse_motion_in_the_destination(cx: &mut TestAppContext) {
    use gpui::ExternalPaths;
    let (_, cx) = open(cx);
    cx.simulate_keystrokes("a");
    assert!(cx.update(|w, _| w.last_input_was_keyboard()));
    let position = AT_HOVER_CONTROL;
    let paths = ExternalPaths([std::path::PathBuf::from("cloud.png")].into_iter().collect());
    cx.simulate_event(FileDropEvent::Entered { position, paths });
    frame(cx);
    assert!(!cx.update(|w, _| w.last_input_was_keyboard()));
    cx.simulate_keystrokes("b");
    cx.simulate_event(FileDropEvent::Pending { position });
    frame(cx);
    assert!(!cx.update(|w, _| w.last_input_was_keyboard()));
    cx.simulate_keystrokes("c");
    cx.simulate_event(FileDropEvent::Submit { position });
    assert!(!cx.update(|w, _| w.last_input_was_keyboard()));
    cx.simulate_keystrokes("d");
    cx.simulate_event(FileDropEvent::Ended);
    assert!(cx.update(|w, _| w.last_input_was_keyboard()));
}
