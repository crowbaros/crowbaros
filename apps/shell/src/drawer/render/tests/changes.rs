use super::{click_drawer_control, review_drawer};
use crate::{
    agent::{AgentIntent, wire::parse_agent_event},
    drawer::{AgentSurface, controls_on_display, selection::selection_rects},
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

fn receive(view: &Entity<AgentSurface>, win: &mut VisualTestContext, reply: Value) {
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&reply).unwrap());
        });
        w.refresh();
    });
    win.run_until_parked();
}

fn check_button(win: &mut VisualTestContext, label: &str, open: bool) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| { n.role() == Role::Button && n.label() == Some(label) && n.is_expanded() == Some(open) }),
        "{label}"
    );
}

#[gpui::test]
fn the_narrow_drawer_opens_changes_by_keyboard_and_wraps_plain_diffs_on_request(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = review_drawer(cx);
    let answer = "An answer that fills the narrow drawer. ".repeat(100);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Write a chapter","answer":answer,"state":"done","changes":{"files":3,"incomplete":true}}
        ]})).unwrap());
        m.agent.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(850.)));
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let title = "Turn 1, 3 files changed · partial";
    check_button(win, title, false);
    let shown = |win: &mut VisualTestContext| {
        view.read_with(win, |v, _| {
            controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|control| control.id == "changes:1")
        })
    };
    win.update(|w, cx| {
        let v = view.read(cx);
        v.scroll.active.handle.scroll_to_bottom();
        w.focus(&v.input.focus_handle(cx), cx);
        w.refresh();
    });
    win.run_until_parked();
    assert!(!shown(win));
    win.simulate_keystrokes("shift-tab");
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
    assert_eq!(focused.label(), Some(title), "{:?}", focused.role());
    assert!(shown(win));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_button(win, title, true);
    let path = "chapters/this-is-a-long-chapter-name-that-must-wrap-in-a-narrow-drawer.txt";
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"files":[
            {"path":path,"kind":"modified","detail":"text"},
            {"path":"cover.png","kind":"added","detail":"binary"},
            {"path":"notes.txt","kind":"deleted","detail":"unavailable"}
        ]}),
    );
    let file = format!("Modified {path}");
    check_button(win, &file, false);
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        for id in ["change-file:1:0", "change-binary:1:1", "change-unavailable:1:2"] {
            let area = frame.controls.iter().find(|(key, _, _)| key == id).unwrap().1;
            assert!(
                area.left() >= px(0.) && area.right() <= px(360.) && area.size.height >= px(36.),
                "{id} {area:?}"
            );
        }
        assert!(!frame.controls.iter().any(|(id, _, _)| id.starts_with("change-diff:")));
    });
    click_drawer_control(&view, win, "change-file:1:0");
    let diff = "@@ -1 +1 @@\n-before\n+after [a link to a different thread](crowbar-thread://child)";
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"file":0,"diff":diff}),
    );
    check_button(win, &file, true);
    assert!(
        !crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Link)
    );
    view.read_with(win, |v, cx| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("change-diff:1:0")[0];
        assert_eq!(segment.display_text, diff);
        let rects = selection_rects(&segment.layout, 0..diff.len());
        assert!(
            rects.len() > 3 && rects.iter().all(|r| r.left() >= px(0.) && r.right() <= px(360.)),
            "{rects:?}"
        );
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("parent"));
        assert_eq!(agent.current_draft(), "Keep this draft");
        assert!(!agent.state().sending());
    });
    click_drawer_control(&view, win, "changes:1");
    check_button(win, title, false);
    view.read_with(win, |v, _| {
        assert!(
            v.quotes
                .last_frame
                .borrow()
                .scope_segments("change-diff:1:0")
                .is_empty()
        );
    });
}

#[test]
fn unavailable_and_partial_histories_are_distinct_from_complete_counts() {
    use crowbar_protocol::lever::ChangeSummary;
    let label = |files, incomplete| super::super::changes::label(ChangeSummary { files, incomplete });
    assert_eq!(label(0, true), "File changes unavailable");
    assert_eq!(label(0, false), "No files changed");
    assert_eq!(label(1, true), "1 file changed · partial");
    assert_eq!(label(2, false), "2 files changed");
}
