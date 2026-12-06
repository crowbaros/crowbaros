//! `patches/gpui-pre-0.3.15-pointer-leave.patch`: a control's hover and its
//! tooltip go when the pointer leaves the control, however it leaves (#615).
//!
//! A mouse usually moves across the window before it leaves, so GPUI sees the
//! pointer off the control first. An absolute pointer, like a VM's tablet,
//! can jump from on the control to another window: the window then hears
//! `wl_pointer.leave` with no motion before it, which GPUI gives as
//! `MouseExited`. The dock's label is an `on_hover` and the Agent surface's
//! YOLO switch a `tooltip`, so each is tried both ways.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, Modifiers, MouseExitEvent, ParentElement, Pixels, Point,
    Render, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div, px,
};

/// More than GPUI waits before it shows a tooltip.
const TOOLTIP_DELAY: Duration = Duration::from_secs(1);

/// On the hover control, on the tooltip control, and on neither.
const ON_HOVER: Point<Pixels> = Point { x: px(10.), y: px(10.) };
const ON_TOOLTIP: Point<Pixels> = Point {
    x: px(110.),
    y: px(10.),
};
const ON_NEITHER: Point<Pixels> = Point {
    x: px(60.),
    y: px(150.),
};

struct Controls {
    hovered: Rc<Cell<bool>>,
    tip_drawn: Rc<Cell<bool>>,
}

struct Tip(Rc<Cell<bool>>);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.set(true);
        div().w(px(40.)).h(px(16.)).child("Tip")
    }
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hovered = self.hovered.clone();
        let tip_drawn = self.tip_drawn.clone();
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

struct Setup {
    hovered: Rc<Cell<bool>>,
    tip_drawn: Rc<Cell<bool>>,
}

fn open(cx: &mut TestAppContext) -> (Setup, &mut VisualTestContext) {
    let hovered = Rc::new(Cell::new(false));
    let tip_drawn = Rc::new(Cell::new(false));
    let (_, cx) = cx.add_window_view({
        let hovered = hovered.clone();
        let tip_drawn = tip_drawn.clone();
        |_, _| Controls { hovered, tip_drawn }
    });
    frame(cx);
    (Setup { hovered, tip_drawn }, cx)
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

/// Whether a frame drawn now draws the tooltip.
fn tip_shows(setup: &Setup, cx: &mut VisualTestContext) -> bool {
    setup.tip_drawn.set(false);
    cx.update(|window, _| window.refresh());
    frame(cx);
    setup.tip_drawn.get()
}

fn show_tip(setup: &Setup, cx: &mut VisualTestContext) {
    move_to(cx, ON_TOOLTIP);
    cx.executor().advance_clock(TOOLTIP_DELAY);
    cx.run_until_parked();
    frame(cx);
    assert!(tip_shows(setup, cx), "the tooltip did not show under the pointer");
}

#[gpui::test]
fn hover_goes_when_the_pointer_moves_off_the_control(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    move_to(cx, ON_HOVER);
    assert!(setup.hovered.get());
    move_to(cx, ON_NEITHER);
    assert!(!setup.hovered.get());
}

#[gpui::test]
fn hover_goes_when_the_pointer_leaves_the_window_from_the_control(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    move_to(cx, ON_HOVER);
    assert!(setup.hovered.get());
    leave(cx, ON_HOVER);
    assert!(!setup.hovered.get(), "the hover came back after the pointer left");
    frame(cx);
    assert!(
        !setup.hovered.get(),
        "the hover came back a frame after the pointer left"
    );
}

#[gpui::test]
fn tooltip_goes_when_the_pointer_moves_off_the_control(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    show_tip(&setup, cx);
    move_to(cx, ON_NEITHER);
    assert!(!tip_shows(&setup, cx));
}

#[gpui::test]
fn tooltip_goes_when_the_pointer_leaves_the_window_from_the_control(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    show_tip(&setup, cx);
    leave(cx, ON_TOOLTIP);
    assert!(!tip_shows(&setup, cx), "the tooltip stayed after the pointer left");
}

#[gpui::test]
fn a_tooltip_waiting_to_show_does_not_show_after_the_pointer_left(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    move_to(cx, ON_TOOLTIP);
    leave(cx, ON_TOOLTIP);
    cx.executor().advance_clock(TOOLTIP_DELAY);
    cx.run_until_parked();
    assert!(!tip_shows(&setup, cx), "the tooltip showed after the pointer left");
}

#[gpui::test]
fn hover_and_tooltip_come_back_when_the_pointer_comes_back(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    move_to(cx, ON_HOVER);
    leave(cx, ON_HOVER);
    // GPUI's Wayland window gives the pointer's entry as a move.
    move_to(cx, ON_HOVER);
    assert!(setup.hovered.get());
    leave(cx, ON_HOVER);
    show_tip(&setup, cx);
}
