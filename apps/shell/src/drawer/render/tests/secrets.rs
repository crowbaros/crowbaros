// SPDX-License-Identifier: MIT
use super::{child_drawer, click_drawer_control};
use crate::{agent::wire::parse_agent_event, drawer::AgentSurface};
use crowbar_ui::TextInput;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, Window, px, size};
use serde_json::{Value, json};

fn form(cx: &mut TestAppContext, fields: Value, link: bool) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    request_form(cx, fields, link, false)
}

fn request_form(
    cx: &mut TestAppContext,
    fields: Value,
    link: bool,
    native: bool,
) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    cx.update(crate::composer::bind);
    cx.update(crate::ui::bind_keys);
    let model = child_drawer(cx);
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
    let mut turn = json!({
        "turn":1, "state":"working", "message":"Connect", "requests":[{
            "request":"ask", "kind":"request_secret", "title":"Example sign-in", "state":"waiting", "secret":secret
        }]
    });
    if native {
        turn["subagents"] = json!([{"subagent":"helper","title":"Check account","state":"working"}]);
        turn["requests"][0]["subagent"] = json!("helper");
    }
    model.update(win, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "working":true, "turns":[turn]
            }))
            .unwrap(),
        );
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
    assert!(super::projects::has(
        win,
        Role::Status,
        "Waiting for Lever to confirm your answer."
    ));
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
fn private_buttons_use_the_drawers_disabled_primary_and_focus_fills(cx: &mut TestAppContext) {
    use super::projects::{control_bounds, focus_outline};

    use crate::drawer::style;
    use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light, warm_paper};
    for theme in [nullkeel_dark(), nullkeel_light(), warm_paper()] {
        let (view, win) = single(cx);
        let model = view.read_with(win, |v, _| v.model.clone());
        model.update(win, |m, _| m.themes = Some(crate::theme_catalog::showing(&theme)));
        win.update(|w, _| w.refresh());
        frame(win);
        let p = view.read_with(win, AgentSurface::palette);
        let assert_fill = |win: &mut VisualTestContext, name: &str, expected| {
            let bounds = control_bounds(&view, win, name).unwrap();
            win.update(|w, _| {
                let target = bounds.scale(w.scale_factor());
                assert!(
                    w.painted_quads().iter().any(|quad| {
                        quad.bounds.contains(&target.center())
                            && (quad.bounds.size.width.0 - target.size.width.0).abs() <= 3. * w.scale_factor()
                            && quad.background.as_solid() == Some(expected)
                    }),
                    "Missing {expected:?} on {name}"
                );
            });
        };
        let accent = gpui::Hsla::from(gpui::rgb(p.accent));
        assert_fill(win, "secret-submit:ask", accent.opacity(0.5));
        click_drawer_control(&view, win, "secret-field:ask:0");
        win.simulate_input("private-fixture");
        frame(win);
        assert_fill(win, "secret-submit:ask", accent);
        for (name, label, fill) in [
            ("secret-reveal:ask:0", "Show Passphrase", p.surface),
            ("secret-decline:ask", "Decline", p.surface),
            ("secret-submit:ask", "Submit", p.accent),
        ] {
            win.simulate_keystrokes("tab");
            assert_focus(win, label);
            focus_outline(&view, win, name);
            assert_fill(win, name, gpui::rgb(fill).into());
        }
        let hover = style::mix(style::block_fill(p), p.text, 0.06);
        assert_ne!(hover, style::block_fill(p));
        for name in ["secret-reveal:ask:0", "secret-decline:ask"] {
            let button = control_bounds(&view, win, name).unwrap();
            win.simulate_mouse_move(button.center(), None, Default::default());
            frame(win);
            assert_fill(win, name, gpui::rgb(hover).into());
        }
    }
}

#[gpui::test]
fn escape_cancels_a_column_drag_before_declining_a_private_request(cx: &mut TestAppContext) {
    use super::projects::control_bounds;
    use gpui::{MouseButton, point};

    let (view, win) = single(cx);
    win.simulate_resize(size(px(1160.), px(780.)));
    frame(win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    let divider = |win: &mut VisualTestContext| control_bounds(&view, win, "resize-threads").unwrap().center();
    let start = divider(win);
    let end = point(start.x + px(36.), start.y);
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    frame(win);
    assert_eq!(divider(win), end);
    assert_focus(win, "Passphrase");
    win.simulate_keystrokes("escape");
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    frame(win);
    assert_sending(&view, win, None);
    assert_eq!(divider(win), start);
    assert_focus(win, "Passphrase");
    assert_disabled(win, false);
    win.simulate_keystrokes("escape");
    frame(win);
    assert_sending(&view, win, Some("declined"));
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
                    && description.contains("This request closes ")
                    && description.contains("Lever sends the Agent paths to temporary files.")
                    && description.contains("Other apps on your account can read the files for up to 24 hours.")
            })
    }));
}

#[gpui::test]
fn a_private_field_stays_focused_and_ready_to_submit_when_the_requesting_turn_finishes(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let fields = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    super::projects::deliver(&view, win, json!({"event":"done","thread":"parent","turn":1}));
    assert_focus(win, "Passphrase");
    win.update(|_, cx| assert!(fields[0].read(cx).text() == "unfinished-fixture"));
    assert_disabled(win, false);
    win.simulate_keystrokes("enter");
    frame(win);
    assert_sending(&view, win, Some("provided"));
    assert_cleared(win, &fields);
}

#[gpui::test]
fn an_open_private_card_on_an_interrupted_turn_still_accepts_an_answer(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let request = view.read_with(win, |v, cx| {
        serde_json::to_value(&v.model.read(cx).agent.state().turns()[0].requests[0]).unwrap()
    });
    super::projects::deliver(
        &view,
        win,
        json!({
            "reply":"resumed","thread":"parent","working":false,
            "turns":[{"turn":1,"state":"interrupted","message":"Connect","requests":[request]}]
        }),
    );
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    win.simulate_keystrokes("enter");
    frame(win);
    assert_sending(&view, win, Some("provided"));
}

#[gpui::test]
fn interruption_keeps_the_private_field_only_until_lever_withdraws_it(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let fields = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    super::projects::deliver(&view, win, json!({"event":"interrupted","thread":"parent","turn":1}));
    assert_focus(win, "Passphrase");
    assert_disabled(win, false);
    super::projects::deliver(
        &view,
        win,
        json!({"event":"request","thread":"parent","turn":1,"request":"ask","kind":"request_secret",
            "title":"Example sign-in","state":"withdrawn","answer":"restarted"}),
    );
    assert_cleared(win, &fields);
    assert!(!super::projects::has(win, Role::Button, "Submit"));
    assert!(super::projects::has(
        win,
        Role::Group,
        "Example sign-in · Lever restarted"
    ));
    win.simulate_keystrokes("enter");
    frame(win);
    assert_sending(&view, win, None);
}

#[gpui::test]
fn an_interrupted_turn_without_a_private_form_has_no_answer_controls(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    super::projects::deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","working":false,
        "turns":[{"turn":1,"state":"interrupted","message":"Connect","requests":[
            {"request":"ask","kind":"request_secret","title":"Example sign-in","state":"waiting"}
        ]}]}),
    );
    assert!(!super::projects::has(win, Role::Button, "Submit"));
    view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.pending_ask().is_none()));
}

#[gpui::test]
fn revisiting_the_visible_private_request_preserves_input_only_for_the_same_form(cx: &mut TestAppContext) {
    use super::projects::deliver;

    let (view, win) = single(cx);
    let link = json!({"thread":"parent","turn":1,"request":"ask"});
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{
            "thread":"parent","working":true,"waiting":true,
            "pending":[{"link":link,"title":"Example sign-in"}]
        }]}),
    );
    let request = view.read_with(win, |v, cx| {
        serde_json::to_value(&v.model.read(cx).agent.state().turns()[0].requests[0]).unwrap()
    });
    let mut reply = json!({"reply":"request-source","link":link,"source":{
        "thread":"parent","working":true,
        "turns":[{"turn":1,"state":"working","message":"Connect","requests":[request]}]
    }});
    let fields = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, reply.clone());
    assert_focus(win, "Collapse Example sign-in");
    assert_disabled(win, false);
    win.update(|_, cx| assert!(fields[0].read(cx).text() == "unfinished-fixture"));
    reply["source"]["turns"][0]["requests"][0]["secret"]["reason"] = json!("Connect to a different service");
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, reply);
    assert_focus(win, "Collapse Example sign-in");
    assert_cleared(win, &fields);
    assert_disabled(win, true);
    assert_sending(&view, win, None);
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
    let (view, win) = request_form(cx, json!([{"name":"secret","label":"Passphrase"}]), false, true);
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
        ("answered", "submitted", "Submitted"),
        ("answered", "delivering", "Submitted"),
        ("answered", "provided", "Provided"),
        ("answered", "declined", "Declined"),
        ("withdrawn", "timed_out", "Timed out"),
        ("withdrawn", "stopped", "Stopped"),
        ("withdrawn", "archived", "Archived"),
        ("withdrawn", "deleted", "Deleted"),
        ("withdrawn", "restarted", "Lever restarted"),
        ("withdrawn", "access_changed", "Access changed"),
        ("withdrawn", "model_changed", "Model changed"),
        ("withdrawn", "session_changed", "Session changed"),
        ("withdrawn", "folder_changed", "Folder changed"),
        ("withdrawn", "goal_changed", "Goal changed"),
        ("withdrawn", "interrupted", "Interrupted"),
        ("withdrawn", "uncertain", "Delivery unconfirmed"),
        ("withdrawn", "undelivered", "Couldn’t deliver input"),
        ("withdrawn", "unavailable", "Couldn’t save input"),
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
        assert!(super::projects::has(win, Role::Group, &receipt), "{text:?}");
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
fn digits_after_interrupted_private_input_cannot_answer_a_queued_question(cx: &mut TestAppContext) {
    use super::projects::deliver;

    for (state, answer, trailing_keys, shortcut) in [
        ("answered", "provided", "1", "1"),
        ("answered", "declined", "alt-1", "alt-1"),
        ("withdrawn", "timed_out", "1 2 3 enter", "1"),
    ] {
        let (view, win) = single(cx);
        let fields = inputs(&view, win);
        click_drawer_control(&view, win, "secret-field:ask:0");
        win.simulate_input("unfinished-fixture");
        deliver(
            &view,
            win,
            json!({
                "event":"request","thread":"parent","turn":1,"request":"next","kind":"question","state":"waiting",
                "questions":[{"id":"day","prompt":"Which day?","options":[{"id":"today","label":"Today"}]}]
            }),
        );
        assert_focus(win, "Passphrase");
        deliver(
            &view,
            win,
            json!({
                "event":"request","thread":"parent","turn":1,"request":"ask","kind":"request_secret",
                "title":"Example sign-in","state":state,"answer":answer
            }),
        );
        frame(win);
        assert_cleared(win, &fields);
        win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
        win.simulate_keystrokes(trailing_keys);
        frame(win);
        win.executor().advance_clock(std::time::Duration::from_millis(220));
        frame(win);
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            let question = agent.pending_question().unwrap();
            assert!(!question.sending, "{answer}");
            assert!(question.selected_options.is_empty());
            assert!(question.custom_answer.is_empty());
            assert!(agent.current_draft().is_empty());
            assert!(v.question_advance_task.is_none());
        });
        win.simulate_keystrokes("tab");
        frame(win);
        win.update(|w, cx| assert!(!view.read(cx).focus.is_focused(w)));
        win.simulate_keystrokes(shortcut);
        frame(win);
        win.executor().advance_clock(std::time::Duration::from_millis(220));
        frame(win);
        view.read_with(win, |v, cx| {
            assert!(v.model.read(cx).agent.pending_question().unwrap().sending);
        });
    }
}

#[gpui::test]
fn disconnecting_during_private_input_clears_the_fields_and_returns_focus_to_the_drawer(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    let fields = inputs(&view, win);
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("unfinished-fixture");
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        m.agent.handle_event(crate::agent::AgentEvent::Disconnected);
    });
    win.update(|w, _| w.refresh());
    frame(win);
    assert_cleared(win, &fields);
    let message = "Fields cleared. Reconnecting to Lever…";
    assert!(super::projects::has(win, Role::Status, message));
    win.simulate_keystrokes("x y z");
    frame(win);
    win.update(|w, cx| {
        let drawer = view.read(cx);
        assert!(drawer.focus.is_focused(w));
        assert!(drawer.input.read(cx).text().is_empty());
        assert!(drawer.model.read(cx).agent.current_draft().is_empty());
    });
    click_drawer_control(&view, win, "pending-ask-toggle:ask");
    frame(win);
    assert!(!super::projects::has(win, Role::Status, message));
}

#[gpui::test]
fn a_failed_sign_in_link_shows_an_alert_only_in_the_active_private_form(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, win) = request_form(cx, json!([{"name":"secret","label":"Passphrase"}]), true, true);
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        m.launcher_client = crate::launcher_client::LauncherClient::with_socket(dir.path().join("absent.sock"));
    });
    click_drawer_control(&view, win, "subagent:helper");
    frame(win);
    click_drawer_control(&view, win, "secret-open:ask");
    frame(win);
    let message = "Could not open the link in your browser.";
    assert!(super::projects::has(win, Role::Alert, message));
    assert_sending(&view, win, None);
    click_drawer_control(&view, win, "pending-ask-toggle:ask");
    frame(win);
    click_drawer_control(&view, win, "pending-ask-toggle:ask");
    frame(win);
    assert!(!super::projects::has(win, Role::Alert, message));
    assert!(model.read_with(win, |m, _| m.agent.state().error().is_none()));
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
    click_drawer_control(&view, win, "secret-field:ask:0");
    win.simulate_input("new-fixture");
    win.update(|w, cx| {
        assert!(!reopened[0].read(cx).is_empty());
        view.update(cx, |v, cx| v.prepare_put_away(w, cx));
        assert!(reopened[0].read(cx).is_empty());
    });
}

#[gpui::test]
fn a_private_request_shows_the_number_of_queued_asks(cx: &mut TestAppContext) {
    let (view, win) = single(cx);
    super::projects::deliver(
        &view,
        win,
        json!({
            "event":"request","thread":"parent","turn":1,"request":"next","kind":"command",
            "title":"Read the file","state":"waiting","answers":[{"answer":"once","name":"Allow once"}]
        }),
    );
    assert_eq!(inputs(&view, win).len(), 1);
    assert!(super::projects::has(win, Role::Status, "Ask 1/2"));
}

#[gpui::test]
fn a_long_sign_in_host_fits_the_button_and_is_available_in_full(cx: &mut TestAppContext) {
    use super::projects::{control_bounds, deliver, has, show_tip};

    let (view, win) = single(cx);
    const TIP: &str = "Tip: Open sign-in.reading-list.external-accounts.north-america.membership.test.example.org";
    let host = TIP.strip_prefix("Tip: Open ").unwrap();
    win.simulate_resize(size(px(320.), px(760.)));
    deliver(
        &view,
        win,
        json!({
            "event":"request","thread":"parent","turn":1,"request":"ask","kind":"request_secret",
            "title":"Example sign-in","state":"waiting","secret":{
                "reason":"Connect","fields":[{"name":"secret","label":"Passphrase"}],
                "url":format!("https://{host}/sign-in"),"expires_at":4102444800_i64,"ttl_seconds":86400
            }
        }),
    );
    frame(win);
    let open = control_bounds(&view, win, "secret-open:ask").unwrap();
    assert!(
        open.left() >= px(0.) && open.right() <= px(320.) && open.size.height <= px(40.),
        "{open:?}"
    );
    assert!(has(win, Role::Button, &format!("Open {host}")));
    win.simulate_mouse_move(open.center(), None, Default::default());
    show_tip(win);
    assert!(win.debug_bounds(TIP).is_some());
}

fn assert_visible_field(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    index: usize,
) -> gpui::Bounds<gpui::Pixels> {
    use super::projects::control_bounds;

    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let clip = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Request details"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let field = control_bounds(view, win, &format!("secret-field:ask:{index}")).unwrap();
    let scaled = win.update(|w, _| field.scale(w.scale_factor()));
    assert!(
        field.size.height >= px(24.) && f64::from(scaled.top().0) >= clip.y0 && f64::from(scaled.bottom().0) <= clip.y1,
        "Field {index} {scaled:?} outside {clip:?}"
    );
    let viewport = win.update(|w, _| w.viewport_size());
    let decline = control_bounds(view, win, "secret-decline:ask").unwrap();
    let submit = control_bounds(view, win, "secret-submit:ask").unwrap();
    assert!(
        decline.left() >= px(0.)
            && decline.right() < submit.left()
            && submit.right() <= viewport.width
            && field.bottom() <= submit.top()
            && submit.bottom() <= viewport.height
            && decline.bottom() <= viewport.height,
        "{decline:?} and {submit:?} inside {viewport:?}"
    );
    field
}

#[gpui::test]
fn a_focused_private_field_can_be_scrolled_away_until_the_window_resizes(cx: &mut TestAppContext) {
    let fields: Vec<_> = (0..8)
        .map(|i| json!({"name":format!("field{i}"),"label":format!("Field {i}")}))
        .collect();
    let (view, win) = form(cx, json!(fields), true);
    win.simulate_resize(size(px(320.), px(400.)));
    frame(win);
    let fields = inputs(&view, win);
    win.update(|w, cx| w.focus(&fields[0].focus_handle(cx), cx));
    assert_focus(win, "Field 0");
    frame(win);
    let first = assert_visible_field(&view, win, 0);
    super::visible_turns::wheel_at(win, first.center(), -1000.);
    frame(win);
    win.update(|w, _| w.refresh());
    assert_focus(win, "Field 0");
    assert_visible_field(&view, win, 7);
    win.simulate_resize(size(px(340.), px(420.)));
    assert_focus(win, "Field 0");
    frame(win);
    assert_visible_field(&view, win, 0);
}

#[gpui::test]
fn all_eight_private_fields_scroll_into_view_on_a_short_display(cx: &mut TestAppContext) {
    let labels: Vec<_> = (0..8)
        .map(|i| {
            if i == 3 {
                "Recovery code for the service account ".repeat(6)
            } else {
                format!("Field {i}")
            }
        })
        .collect();
    let fields: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| json!({"name":format!("field{i}"),"label":label}))
        .collect();
    for native in [true, false] {
        for (width, height) in [(420., 560.), (213., 448.), (320., 400.), (240., 300.), (213., 133.)] {
            let (view, win) = request_form(cx, json!(fields), true, native);
            if native {
                click_drawer_control(&view, win, "subagent:helper");
                frame(win);
                assert!(super::projects::control_bounds(&view, win, "subagent-close").is_some());
            }
            win.simulate_resize(size(px(width), px(height)));
            frame(win);
            let fields = inputs(&view, win);
            win.update(|w, cx| w.focus(&fields[0].focus_handle(cx), cx));
            for (index, label) in labels.iter().enumerate() {
                assert_focus(win, label);
                frame(win);
                assert_visible_field(&view, win, index);
                win.simulate_input("example-value");
                win.simulate_keystrokes("enter");
            }
            frame(win);
            assert_sending(&view, win, Some("provided"));
            assert_cleared(win, &fields);
        }
    }
}

#[gpui::test]
fn a_failed_sign_in_stays_visible_with_the_keyboard_on_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for native in [false, true] {
        for (width, height) in [(420., 960.), (213., 448.), (320., 400.), (240., 300.), (213., 133.)] {
            let (view, win) = request_form(cx, json!([{"name":"secret","label":"Passphrase"}]), true, native);
            let model = view.read_with(win, |v, _| v.model.clone());
            model.update(win, |m, _| {
                m.launcher_client = crate::launcher_client::LauncherClient::with_socket(dir.path().join("absent.sock"));
            });
            if native {
                click_drawer_control(&view, win, "subagent:helper");
                frame(win);
            }
            win.simulate_resize(size(px(width), px(height)));
            frame(win);
            let heading = view.read_with(win, |v, _| v.decision_focus().unwrap().heading.clone());
            win.update(|w, cx| w.focus(&heading, cx));
            win.simulate_keystrokes("tab");
            frame(win);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            if tree
                .nodes
                .iter()
                .any(|(id, n)| *id == tree.focus && n.label() == Some("Request details"))
            {
                win.simulate_keystrokes("tab");
            }
            assert_focus(win, "Open example.org");
            win.simulate_keystrokes("enter");
            frame(win);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let bounds = |label| {
                tree.nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(label))
                    .and_then(|(_, n)| n.bounds())
            };
            let clip = bounds("Request details").unwrap();
            let alert = bounds("Could not open the link in your browser.");
            assert!(
                alert.is_some_and(|a| a.y0 >= clip.y0 && a.y1 <= clip.y1),
                "{width} × {height}, native {native}, {alert:?} in {clip:?}"
            );
            assert_focus(win, "Retry example.org");
            assert_sending(&view, win, None);
        }
    }
}

#[gpui::test]
fn a_pasted_key_can_fill_one_empty_masked_field_without_submitting_the_request(cx: &mut TestAppContext) {
    let (view, win) = form(
        cx,
        json!([
            {"name":"login","label":"Login","secret":false},
            {"name":"password","label":"Password"}
        ]),
        false,
    );
    let fields = inputs(&view, win);
    let key = format!("ghp_{}", "a".repeat(36));
    win.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("KEY={key}\nOther words"))));
    win.simulate_keystrokes("ctrl-v");
    frame(win);
    assert_cleared(win, &fields);
    assert!(super::projects::has(win, Role::Button, "Fill request"));
    super::focus_button(win, "Fill request");
    win.simulate_keystrokes("space");
    assert_focus(win, "Password");
    win.update(|_, cx| {
        assert!(fields[0].read(cx).is_empty());
        assert!(fields[1].read(cx).is_masked());
        assert!(fields[1].read(cx).text() == key);
    });
    assert_sending(&view, win, None);
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.draft, "KEY=[private]\nOther words");
        assert!(snap.staged_secrets.is_empty());
        assert!(!format!("{snap:?}").contains(&key));
    });
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(!format!("{:?}", tree.nodes).contains(&key));
}

#[gpui::test]
fn paste_never_fills_an_ambiguous_revealed_or_occupied_request(cx: &mut TestAppContext) {
    for case in ["multiple", "revealed", "occupied", "changed"] {
        let (view, win) = if case == "multiple" {
            form(
                cx,
                json!([{"name":"one","label":"One"},{"name":"two","label":"Two"}]),
                false,
            )
        } else {
            single(cx)
        };
        let fields = inputs(&view, win);
        win.update(|_, cx| {
            fields[0].update(cx, |input, cx| match case {
                "revealed" => input.set_masked(false, cx),
                "occupied" => input.set_text("example", cx),
                _ => {}
            });
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("ghp_{}", "a".repeat(36))));
        });
        win.simulate_keystrokes("ctrl-v");
        frame(win);
        if case == "changed" {
            assert!(super::projects::has(win, Role::Button, "Fill request"));
            win.update(|_, cx| fields[0].update(cx, |input, cx| input.set_text("example", cx)));
            frame(win);
        }
        assert!(super::projects::has(win, Role::Button, "Keep private"));
        assert!(!super::projects::has(win, Role::Button, "Fill request"));
        assert_sending(&view, win, None);
    }
}
