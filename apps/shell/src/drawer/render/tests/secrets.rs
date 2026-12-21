// SPDX-License-Identifier: MIT
use super::{click_drawer_control, review_drawer};
use crate::{agent::wire::parse_agent_event, drawer::AgentSurface};
use crowbar_ui::TextInput;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, Window, px, size};
use serde_json::{Value, json};

fn form(cx: &mut TestAppContext, fields: Value, link: bool) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    cx.update(crate::composer::bind);
    cx.update(crate::ui::bind_keys);
    let model = review_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
    win.simulate_resize(size(px(420.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut secret = json!({
        "reason":"Connect to the service", "fields":fields, "expires_at":4102444800_i64, "ttl_seconds":86400
    });
    if link {
        secret["url"] = json!("https://example.org/sign-in");
    }
    model.update(win, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({
            "reply":"resumed", "thread":"parent", "working":true, "turns":[{
                "turn":1, "state":"working", "message":"Connect", "requests":[{
                    "request":"ask", "kind":"request_secret", "title":"Example sign-in", "state":"waiting", "secret":secret
                }]
            }]
        })).unwrap());
    });
    win.update(|w, _| w.refresh());
    frame(win);
    (view, win)
}

fn frame(win: &mut VisualTestContext) {
    win.run_until_parked();
    win.update(Window::simulate_next_frame);
    win.run_until_parked();
}

fn inputs(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Vec<Entity<TextInput>> {
    view.read_with(win, |v, _| {
        v.decision_focus().unwrap().secret.as_ref().unwrap().inputs.clone()
    })
}

fn assert_focus(win: &mut VisualTestContext, label: &str) {
    frame(win);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(focused.1.label(), Some(label), "{:?}", focused.1.role());
}

fn assert_disabled(win: &mut VisualTestContext, disabled: bool) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let submit = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Button && n.label() == Some("Submit"))
        .unwrap();
    assert_eq!(submit.1.is_disabled(), disabled);
}

fn assert_cleared(win: &mut VisualTestContext, inputs: &[Entity<TextInput>]) {
    win.update(|_, cx| assert!(inputs.iter().all(|input| input.read(cx).is_empty())));
}

fn assert_sending(view: &Entity<AgentSurface>, win: &mut VisualTestContext, expected: Option<&str>) {
    view.read_with(win, |v, cx| {
        let request = &v.model.read(cx).agent.state().turns()[0].requests[0];
        assert_eq!(request.sending.as_deref(), expected);
    });
}

#[gpui::test]
fn a_private_form_tabs_through_fields_and_controls_and_only_submits_complete_answers(cx: &mut TestAppContext) {
    let (view, win) = form(
        cx,
        json!([
            {"name":"login","label":"Login","secret":false},
            {"name":"password","label":"Password"},
            {"name":"code","label":"Code","optional":true}
        ]),
        true,
    );
    let fields = inputs(&view, win);
    win.update(|w, cx| {
        assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
        assert!(!fields[0].read(cx).is_masked());
        assert!(fields[1].read(cx).is_masked() && fields[2].read(cx).is_masked());
    });
    assert_disabled(win, true);
    click_drawer_control(&view, win, "secret-submit:ask");
    assert_sending(&view, win, None);
    click_drawer_control(&view, win, "secret-field:ask:0");
    assert_focus(win, "Login");
    win.simulate_keystrokes("shift-tab");
    assert_focus(win, "Open example.org");
    win.simulate_keystrokes("tab");
    win.simulate_input("fixture-user");
    win.simulate_keystrokes("enter");
    assert_focus(win, "Password");
    assert_disabled(win, true);
    win.simulate_input("private-fixture");
    win.simulate_keystrokes("tab");
    assert_focus(win, "Show Password");
    win.simulate_keystrokes("space");
    frame(win);
    win.update(|_, cx| {
        assert!(!fields[1].read(cx).is_masked());
        assert!(fields[2].read(cx).is_masked());
    });
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(!tree.nodes.iter().any(|(_, node)| {
        [node.label(), node.value(), node.description()]
            .into_iter()
            .flatten()
            .any(|s| s.contains("private-fixture"))
    }));
    win.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("untouched".into())));
    win.simulate_keystrokes("shift-tab ctrl-a ctrl-c");
    assert_focus(win, "Password");
    assert_eq!(
        win.read_from_clipboard().and_then(|item| item.text()).as_deref(),
        Some("untouched")
    );
    win.simulate_keystrokes("tab");
    assert_disabled(win, false);
    for label in ["Code (optional)", "Show Code", "Decline", "Submit"] {
        win.simulate_keystrokes("tab");
        assert_focus(win, label);
    }
    win.simulate_keystrokes("shift-tab shift-tab shift-tab");
    assert_focus(win, "Code (optional)");
    win.simulate_keystrokes("enter");
    frame(win);
    assert_sending(&view, win, Some("provided"));
    assert_cleared(win, &fields);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

fn single(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    form(
        cx,
        json!([{"name":"secret","label":"Passphrase","placeholder":"From the service"}]),
        false,
    )
}

#[gpui::test]
fn escape_in_the_composer_cannot_decline_a_private_request(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("escape");
    frame(win);
    assert_sending(&view, win, None);
}

#[gpui::test]
fn private_fields_describe_the_reason_and_temporary_scope_to_screen_readers(cx: &mut TestAppContext) {
    let (_view, win) = single(cx);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == Role::Group
            && node.description().is_some_and(|description| {
                description.contains("Connect to the service")
                    && description.contains("The Agent gets temporary files for up to 24 hours.")
                    && description.contains("Other apps on your account can read them.")
                    && description.contains("Lever keeps your answer out of chat.")
            })
    }));
}

#[gpui::test]
fn private_input_is_cleared_on_collapse_and_escape_declines_only_the_visible_request(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let old = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("private-fixture");
    click_drawer_control(&view, win, "pending-ask-toggle:ask");
    frame(win);
    assert_cleared(win, &old);
    assert_sending(&view, win, None);
    click_drawer_control(&view, win, "pending-ask-toggle:ask");
    frame(win);
    let new = inputs(&view, win);
    assert_cleared(win, &new);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("another-fixture");
    win.simulate_keystrokes("escape");
    frame(win);
    assert_sending(&view, win, Some("declined"));
    assert_cleared(win, &new);
}

#[gpui::test]
fn a_private_request_from_a_native_helper_names_it_and_uses_the_same_submit_button(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true, "turns":[{
                    "turn":1,"state":"working","message":"Connect",
                    "subagents":[{"subagent":"helper","title":"Check account","state":"working"}],
                    "requests":[{"request":"ask","kind":"request_secret","title":"Example sign-in","subagent":"helper",
                        "state":"waiting","secret":{"reason":"Connect to the service","ttl_seconds":86400,
                            "expires_at":4102444800_i64,"fields":[{"name":"secret","label":"Passphrase"}]}}]
                }]
            }))
            .unwrap(),
        );
    });
    win.update(|w, _| w.refresh());
    frame(win);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Collapse Subagent · Check account · Example sign-in"))
    );
    let fields = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    let limit = crowbar_protocol::lever::MAX_SECRET_FIELD_BYTES;
    win.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("a".repeat(limit + 1))));
    win.simulate_keystrokes("ctrl-v");
    frame(win);
    assert_disabled(win, true);
    win.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("a".repeat(limit))));
    win.simulate_keystrokes("ctrl-v");
    win.simulate_input("z");
    frame(win);
    assert_eq!(fields[0].read_with(win, |input, _| input.text().len()), limit);
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("private-fixture");
    frame(win);
    click_drawer_control(&view, win, "secret-submit:ask");
    frame(win);
    assert_sending(&view, win, Some("provided"));
    assert_cleared(win, &fields);
}

#[gpui::test]
fn private_answers_from_other_clients_and_timeouts_leave_only_the_label_and_outcome(cx: &mut TestAppContext) {
    for (state, answer, status) in [
        ("answered", "provided", "Provided"),
        ("answered", "declined", "Declined"),
        ("withdrawn", "timed_out", "Timed out"),
    ] {
        let (view, win) = single(cx);
        let fields = inputs(&view, win);
        click_drawer_control(&view, win, "secret-field:ask:0");
        win.simulate_input("unfinished-fixture");
        let model = view.read_with(win, |v, _| v.model.clone());
        model.update(win, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "event":"request", "thread":"parent", "turn":1, "kind":"request_secret", "title":"Example sign-in",
                    "request":"ask", "state":state, "answer":answer
                }))
                .unwrap(),
            );
            assert!(m.agent.pending_ask().is_none());
        });
        win.update(|w, _| w.refresh());
        frame(win);
        assert_cleared(win, &fields);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let text: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or_else(|| n.value()))
            .collect();
        let receipt = format!("Example sign-in · {status}");
        assert!(text.contains(&receipt.as_str()), "{text:?}");
        assert!(
            !text.contains(&"Submit") && !text.contains(&"Connect to the service") && !text.contains(&"Passphrase")
        );
        win.simulate_keystrokes("x y z");
        frame(win);
        win.update(|w, cx| {
            let drawer = view.read(cx);
            assert!(drawer.input.read(cx).text().is_empty());
            assert!(drawer.model.read(cx).agent.current_draft().is_empty());
            assert!(drawer.focus.is_focused(w));
        });
    }
}

#[gpui::test]
fn putting_the_drawer_away_wipes_fields_while_the_request_keeps_waiting(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let fields = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    assert!(!fields[0].read_with(win, |input, _| input.is_empty()));
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        m.agent.handle_intent(crate::agent::AgentIntent::DrawerClosed);
    });
    win.update(|w, _| w.refresh());
    frame(win);
    assert_cleared(win, &fields);
    model.update(win, |m, _| {
        m.agent.handle_intent(crate::agent::AgentIntent::DrawerOpened);
    });
    win.update(|w, _| w.refresh());
    frame(win);
    let reopened = inputs(&view, win);
    assert_cleared(win, &reopened);
    assert_sending(&view, win, None);
}

#[gpui::test]
fn all_eight_private_fields_scroll_into_view_on_a_short_display(cx: &mut TestAppContext) {
    let fields: Vec<_> = (0..8)
        .map(|i| json!({"name":format!("field{i}"),"label":format!("Field {i}")}))
        .collect();
    let (view, win) = form(cx, json!(fields), true);
    win.simulate_resize(size(px(320.), px(400.)));
    frame(win);
    let fields = inputs(&view, win);
    win.update(|w, cx| w.focus(&fields[0].focus_handle(cx), cx));
    for index in 0..8 {
        assert_focus(win, &format!("Field {index}"));
        frame(win);
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let bounds = |name: &str| {
                frame
                    .controls
                    .iter()
                    .find(|(id, _, _)| id == name)
                    .unwrap_or_else(|| panic!("Missing {name}"))
                    .1
            };
            let field = bounds(&format!("secret-field:ask:{index}"));
            assert!(
                field.size.height >= px(24.)
                    && field.top() >= px(0.)
                    && field.bottom() <= bounds("secret-submit:ask").top(),
                "{index} {field:?}"
            );
            assert!(bounds("secret-decline:ask").bottom() <= px(400.));
        });
        win.simulate_input("example-value");
        win.simulate_keystrokes("enter");
    }
    frame(win);
    assert_sending(&view, win, Some("provided"));
    assert_cleared(win, &fields);
}
