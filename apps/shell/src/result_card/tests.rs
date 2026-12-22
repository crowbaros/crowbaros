// SPDX-License-Identifier: MIT
use super::{Action, Card, Content, Host, IDLE, Thumbnail, open};
use crate::{launcher_client::LauncherClient, model::Model, tests::test_model};
use crowbar_ui::Icon;
use gpui::{
    App, Context, Entity, IntoElement, MouseExitEvent, Render, Role, TestAppContext, VisualTestContext, Window,
    WindowHandle, px, size,
};
use std::time::Duration;

struct Recording {
    model: Entity<Model>,
    card: Card,
    shown: bool,
    trims: usize,
}

impl Host for Recording {
    fn card(&mut self) -> &mut Card {
        &mut self.card
    }

    fn current(&self, _: &Window, _: &App) -> bool {
        self.shown
    }

    fn dismiss(&mut self, w: &mut Window, _: &mut Context<Self>) {
        w.remove_window();
    }
}

impl Render for Recording {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = Content {
            name: "Recording",
            thumbnail: Thumbnail::Blank(Icon::Video),
            details: "0:42 · 12 MB".into(),
            actions: vec![
                Action::new("Trim", |s: &mut Self, _, _| s.trims += 1),
                Action::new("Delete", Self::dismiss).icon(Icon::Close),
            ],
        };
        self.card.view(content, self.model.read(cx).palette(), w, cx)
    }
}

fn recording(cx: &mut TestAppContext) -> (WindowHandle<Recording>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    let owner = model.clone();
    let handle = cx
        .update(|cx| {
            open(&model, "recording", None, cx, |_| Recording {
                model: owner,
                card: Card::new(None),
                shown: true,
                trims: 0,
            })
        })
        .unwrap();
    let view = VisualTestContext::from_window(handle.into(), cx);
    view.run_until_parked();
    (handle, view)
}

fn click(view: &mut VisualTestContext, label: &'static str) {
    let at = view.debug_bounds(label).unwrap().center();
    view.simulate_click(at, Default::default());
    view.run_until_parked();
}

fn wait(cx: &mut TestAppContext, seconds: u64) {
    cx.executor().advance_clock(Duration::from_secs(seconds));
    cx.run_until_parked();
}

#[gpui::test]
fn another_host_shows_its_own_thumbnail_details_and_actions(cx: &mut TestAppContext) {
    let (_, mut view) = recording(cx);
    for (width, beside_close) in [(384., false), (205., true)] {
        view.simulate_resize(size(px(width), px(72.)));
        view.run_until_parked();
        assert!(view.debug_bounds("Recording thumbnail").is_some());
        let tree = crowbar_ui::assert_window_tree(&mut view);
        assert!(tree.find(Role::Status, "0:42 · 12 MB").is_some());
        for label in ["Trim", "Delete", "Close"] {
            assert!(!tree.find(Role::Button, label).unwrap().disabled, "{label}");
        }
        let [delete, close, trim] = ["Delete", "Close", "Trim"].map(|label| view.debug_bounds(label).unwrap().top());
        assert_eq!(delete == close, beside_close, "{width}");
        assert_eq!(delete == trim, !beside_close, "{width}");
    }
}

#[gpui::test]
fn an_action_runs_only_on_the_current_card_while_it_is_not_busy(cx: &mut TestAppContext) {
    let (handle, mut view) = recording(cx);
    let trims = |cx: &mut TestAppContext| handle.read_with(cx, |s, _| s.trims).unwrap();
    click(&mut view, "Trim");
    assert_eq!(trims(cx), 1);

    handle.update(cx, |s, _, _| s.shown = false).unwrap();
    click(&mut view, "Trim");
    assert_eq!(trims(cx), 1);

    handle
        .update(cx, |s, _, cx| {
            s.shown = true;
            s.card.start("Trimming…", cx);
        })
        .unwrap();
    view.run_until_parked();
    click(&mut view, "Trim");
    assert_eq!(trims(cx), 1);
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, "Trimming…").is_some());
    assert!(tree.find(Role::Button, "Trim").unwrap().disabled);

    handle.update(cx, |s, w, cx| s.card.finish(None, w, cx)).unwrap();
    view.run_until_parked();
    click(&mut view, "Trim");
    assert_eq!(trims(cx), 2);
}

#[gpui::test]
fn resting_the_pointer_pauses_the_time_a_card_has_left(cx: &mut TestAppContext) {
    let (handle, mut view) = recording(cx);
    let open = |cx: &mut TestAppContext| handle.read_with(cx, |_, _| ()).is_ok();
    wait(cx, 3);
    let position = view.debug_bounds("Recording thumbnail").unwrap().center();
    view.simulate_mouse_move(position, None, Default::default());
    view.run_until_parked();
    wait(cx, 60);
    assert!(open(cx));
    view.simulate_event(MouseExitEvent {
        position,
        pressed_button: None,
        modifiers: Default::default(),
    });
    view.run_until_parked();
    wait(cx, 1);
    assert!(open(cx));
    wait(cx, 1);
    assert!(!open(cx));
}

#[gpui::test]
fn a_card_left_alone_closes_after_the_idle_time(cx: &mut TestAppContext) {
    let (handle, _view) = recording(cx);
    wait(cx, IDLE.as_secs() - 1);
    assert!(handle.read_with(cx, |_, _| ()).is_ok());
    wait(cx, 1);
    assert!(handle.read_with(cx, |_, _| ()).is_err());
}

#[gpui::test]
fn a_held_card_stays_with_its_actions_on_until_it_is_released(cx: &mut TestAppContext) {
    let (handle, mut view) = recording(cx);
    handle
        .update(cx, |s, w, cx| {
            s.card = Card::new(None).held();
            s.card.restart(w, cx);
        })
        .unwrap();
    wait(cx, 60);
    click(&mut view, "Trim");
    assert_eq!(handle.read_with(cx, |s, _| s.trims).unwrap(), 1);
    handle.update(cx, |s, w, cx| s.card.finish(None, w, cx)).unwrap();
    wait(cx, 60);
    handle
        .update(cx, |s, w, cx| {
            s.card.release();
            s.card.restart(w, cx);
        })
        .unwrap();
    wait(cx, IDLE.as_secs() - 1);
    assert!(handle.read_with(cx, |_, _| ()).is_ok());
    wait(cx, 1);
    assert!(handle.read_with(cx, |_, _| ()).is_err());
}
