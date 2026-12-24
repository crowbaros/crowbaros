use super::{focus_button, large_text_drawer, press_and_hold, review_drawer};
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::TaskDiscussion;
use gpui::{Focusable, Role, px, size};
use serde_json::json;

#[test]
fn messages_follow_their_group_and_only_the_waiting_child_needs_a_person() {
    let (mut cx, model) = large_text_drawer(review_drawer);
    cx.update(crate::ui::bind_keys);
    let child = json!({"thread":"child","turn":1});
    let parent = json!({"thread":"parent","turn":1});
    let other = json!({"thread":"other","turn":1});
    let mut first = json!({"mode":"read-only+never","id":"count","group":"check","turn":1,"position":0,"access":"commands","purpose":"Examples",
        "state":"done","instance":"work","model":"example","started":1,"ended":5,"child":other,
        "discussion":{"revision":1,"limited":false,"messages":[
            {"id":1,"sender":other,"origin":other,"to":"child","kind":"message","text":"I checked both examples."}]}});
    let waiting = json!({"mode":"read-only+never","id":"test","group":"check","turn":1,"position":1,"access":"commands","purpose":"Draft",
        "state":"working","instance":"work","model":"example","waiting":true,
        "started":crate::agent::unix_now() - 2 * 3600,"child":child});
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"parent",
            "turns":[{"turn":1,"message":"Review the draft","state":"done","tasks":[first,waiting]}]}))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| {
        super::super::AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 440., false, cx)
    });
    win.simulate_resize(size(px(360.), px(1000.)));
    win.run_until_parked();
    let old = first.clone();
    first["discussion"]["revision"] = json!(5);
    first["discussion"]["limited"] = json!(true);
    first["discussion"]["messages"].as_array_mut().unwrap().extend([
        json!({"id":2,"sender":child,"origin":child,"to":"parent","kind":"question","text":"Which section needs a check?"}),
        json!({"id":3,"sender":parent,"origin":child,"to":"child","reply_to":2,"kind":"answer","text":"Check the recovery section."}),
        json!({"id":4,"sender":child,"origin":other,"reply_to":1,"kind":"message","text":"Both examples are covered."}),
    ]);
    model.update(win, |m, _| {
        for task in [&first, &old] {
            m.agent
                .handle_event(parse_agent_event(&json!({"event":"task","thread":"parent","task":task})).unwrap());
        }
    });
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let labels = [
        "Direct · Examples to Draft\nI checked both examples.",
        "Question for parent · Draft\nWhich section needs a check?",
        "Parent’s answer to Draft\nCheck the recovery section.",
        "Group · Draft · Relayed from Examples\nBoth examples are covered.",
        TaskDiscussion::LIMIT_NOTICE,
    ];
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let mut bottom = 0.;
    for text in labels {
        let mut found = tree.nodes.iter().filter(|(_, node)| node.label() == Some(text));
        let (_, node) = found.next().unwrap_or_else(|| panic!("missing {text}"));
        assert!(found.next().is_none());
        assert_eq!(node.role(), Role::Label);
        let bounds = node.bounds().unwrap();
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= 360. * scale && bounds.y0 >= bottom && bounds.height() > 0.,
            "{text} {bounds:?}"
        );
        bottom = bounds.y1;
    }
    let name = tree
        .nodes
        .iter()
        .find_map(|(_, node)| {
            node.label()
                .filter(|s| node.role() == Role::Button && s.starts_with("Draft · Waiting for you"))
        })
        .unwrap();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    focus_button(win, name);
    press_and_hold(win, "enter");
    model.update(win, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("child"));
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"child","title":"Draft",
            "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"commands"},
            "turns":[{"turn":1,"message":"Check the draft.","state":"done","answer":"Checked."}]}))
            .unwrap(),
        );
    });
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    focus_button(win, "Back to parent thread");
    press_and_hold(win, "enter");
    win.update(|w, cx| {
        assert_eq!(model.read(cx).agent.state().thread(), Some("parent"));
        assert!(!model.read(cx).agent.render_snapshot().place.unwrap().composer);
        assert!(view.read(cx).focus.is_focused(w));
    });
}
