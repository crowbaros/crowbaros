// SPDX-License-Identifier: MIT
use super::super::AgentSurface;
use super::{click_drawer_control, focus_button, new_thread_before_inventory, press_and_hold, projects};
use crate::agent::{
    AgentEvent, AgentIntent, StagedDocument, StagedImage,
    types::{MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES},
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};

fn files(target_key: String, count: usize) -> AgentIntent {
    AgentIntent::StageAttachments {
        target_key,
        images: (0..count.min(MAX_SEND_IMAGES))
            .map(|i| StagedImage {
                id: 0,
                mime_type: "image/png".into(),
                width: 4,
                height: 4,
                label: Some(format!("North gallery exhibition plan {i}.png")),
                data_base64: "iVBORw0KGgo=".into(),
                source_path: None,
            })
            .collect(),
        documents: (0..count.min(MAX_SEND_DOCUMENTS))
            .map(|i| {
                let name = format!("Lighting plan for the first floor {i}.txt");
                let path = format!("/work/{name}");
                StagedDocument {
                    id: 0,
                    name,
                    path: path.clone(),
                    canonical_path: path,
                    size: Some(1_048_576),
                }
            })
            .collect(),
        notice: Some("Skipped one folder".into()),
    }
}

fn composer(cx: &mut TestAppContext, count: usize) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Review ");
    win.run_until_parked();
    win.update(|w, cx| {
        model.update(cx, |m, _| {
            let (target, _) = m.agent.attachment_intake_context();
            m.agent.handle_intent(files(target, count));
            let snap = m.agent.render_snapshot();
            assert_eq!(snap.staged_images.len(), count.min(MAX_SEND_IMAGES));
            assert_eq!(snap.staged_documents.len(), count.min(MAX_SEND_DOCUMENTS));
        });
        w.refresh();
    });
    win.run_until_parked();
    (view, win)
}

#[gpui::test]
fn staged_files_leave_the_message_and_send_inside_the_drawer(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, MAX_SEND_IMAGES.max(MAX_SEND_DOCUMENTS));
    for draft in [String::new(), "Review notes.\n".repeat(10)] {
        win.simulate_input(&draft);
        for (width, height) in [
            (360., 320.),
            (320., 345.),
            (360., 400.),
            (320., 480.),
            (427., 520.),
            (360., 560.),
            (427., 960.),
            (760., 480.),
        ] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let send = projects::control_bounds(&view, win, "send").unwrap();
            let composer = win.debug_bounds("composer-surround").unwrap();
            assert!(
                composer.top() >= px(0.)
                    && composer.bottom() <= px(height)
                    && send.bottom() <= px(height)
                    && send.right() <= px(width),
                "{width} {height} {composer:?} {send:?}"
            );
        }
    }
}

#[gpui::test]
fn staged_file_actions_return_typing_to_the_message(cx: &mut TestAppContext) {
    for (name, control, images, documents) in [
        ("Remove North gallery exhibition plan 0.png", "remove-image", 0, 1),
        (
            "Remove Lighting plan for the first floor 0.txt",
            "remove-document",
            1,
            0,
        ),
        ("Clear attachments", "clear-attachments", 0, 0),
        ("Dismiss attachment notice", "dismiss-attachment-notice", 1, 1),
    ] {
        for key in [None, Some("enter"), Some("space")] {
            let (view, win) = composer(cx, 1);
            if let Some(k) = key {
                focus_button(win, name);
                press_and_hold(win, k);
            } else {
                let id = view.read_with(win, |v, cx| {
                    let snap = v.model.read(cx).agent.render_snapshot();
                    match control {
                        "remove-image" => format!("{control}:{}", snap.staged_images[0].id),
                        "remove-document" => format!("{control}:{}", snap.staged_documents[0].id),
                        _ => control.to_owned(),
                    }
                });
                click_drawer_control(&view, win, &id);
            }
            win.simulate_input("here");
            win.run_until_parked();
            view.read_with(win, |v, cx| {
                let snap = v.model.read(cx).agent.render_snapshot();
                assert_eq!(snap.staged_images.len(), images, "{name} {key:?}");
                assert_eq!(snap.staged_documents.len(), documents, "{name} {key:?}");
                assert!(snap.attachment_notice.is_none());
                assert_eq!(snap.draft, "Review here", "{name} {key:?}");
                assert!(!snap.state.sending());
                assert!(!v.has_lightbox());
            });
        }
    }
}

#[gpui::test]
fn a_storage_failure_and_a_skipped_attachment_have_separate_lifetimes(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 1);
    let warning = "Drafts could not be saved. Keep the shell open and check local storage.";
    let storage = |win: &mut VisualTestContext, saved: bool| {
        win.update(|w, cx| {
            view.read(cx).model.clone().update(cx, |m, _| {
                m.agent.handle_event(AgentEvent::DraftStorage { key: None, saved });
            });
            w.refresh();
        });
        win.run_until_parked();
        assert_eq!(projects::has(win, Role::Alert, warning), !saved);
    };
    storage(win, false);
    assert!(projects::has(win, Role::Status, "Skipped one folder"));
    click_drawer_control(&view, win, "dismiss-attachment-notice");
    assert!(!projects::has(win, Role::Status, "Skipped one folder"));
    assert!(projects::has(win, Role::Alert, warning));
    assert!(!projects::has(win, Role::Button, "Dismiss attachment notice"));
    storage(win, true);
}

fn staged_review_target(
    cx: &mut gpui::TestAppContext,
    width: f32,
) -> (gpui::Entity<AgentSurface>, &mut gpui::VisualTestContext) {
    use crate::agent::{AgentIntent, slash::Run};
    use crowbar_protocol::lever::TurnDelegate;
    use gpui::{Focusable, px, size};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(width), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Review ");
    win.run_until_parked();
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch_intent(
                AgentIntent::Pick(Run::PickDelegate {
                    prefix: "Review ".into(),
                    delegate: TurnDelegate {
                        instance: "work".into(),
                        name: "Claude Code".into(),
                        model: "claude-collection-04-long-name".into(),
                        effort: "high".into(),
                    },
                }),
                w,
                cx,
            );
        });
    });
    win.run_until_parked();
    (view, win)
}

#[gpui::test]
fn the_staged_delegate_keeps_effort_and_remove_visible_with_a_long_model(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};
    let (view, win) = staged_review_target(cx, 427.);
    for width in [360., 427., 320.] {
        win.simulate_resize(size(px(width), px(480.)));
        win.run_until_parked();
        let composer = win.debug_bounds("composer-surround").unwrap();
        let remove = projects::control_bounds(&view, win, "remove-staged-delegate").unwrap();
        assert!(
            remove.size.width >= px(22.) && remove.right() <= composer.right(),
            "{remove:?} {composer:?}"
        );
        let model = "claude-collection-04-long-name";
        assert!(projects::has(win, Role::Label, model));
        let field = win.debug_bounds("staged-delegate-model").unwrap();
        assert!(
            field.right() <= remove.left() && field.size.width >= px(190.),
            "{field:?} {remove:?}"
        );
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label().or_else(|| n.value()) == Some("high"))
        );
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label()
                    == Some("Delegation target: Claude Code · claude-collection-04-long-name · high"))
        );
    }
}

#[gpui::test]
fn removing_a_delegate_returns_the_next_keystroke_to_the_draft(cx: &mut gpui::TestAppContext) {
    for (width, key) in [(427., None), (360., None), (360., Some("space")), (360., Some("enter"))] {
        let (view, win) = staged_review_target(cx, width);
        if let Some(key) = key {
            focus_button(win, "Remove delegate target");
            press_and_hold(win, key);
        } else {
            let remove = projects::control_bounds(&view, win, "remove-staged-delegate").unwrap();
            win.simulate_click(remove.center(), Default::default());
        }
        win.run_until_parked();
        win.simulate_input("this");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let ctrl = &v.model.read(cx).agent;
            assert!(ctrl.render_snapshot().staged_delegate.is_none());
            assert_eq!(ctrl.current_draft(), "Review this", "{key:?}");
            assert!(!ctrl.state().sending());
        });
    }
}

#[gpui::test]
fn tab_and_the_wheel_reach_the_last_document_in_a_short_drawer(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, MAX_SEND_IMAGES.max(MAX_SEND_DOCUMENTS));
    let (first, last) = view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        (
            format!("remove-image:{}", snap.staged_images[0].id),
            format!("remove-document:{}", snap.staged_documents.last().unwrap().id),
        )
    });
    for height in [320., 480., 720.] {
        win.simulate_resize(size(px(360.), px(height)));
        win.run_until_parked();
        let viewport = win.debug_bounds("staged-material").unwrap();
        let check = |win: &mut VisualTestContext, id: &str| {
            let target = projects::control_bounds(&view, win, id).unwrap_or_else(|| panic!("{id} at {height}"));
            assert!(
                viewport.left() <= target.left()
                    && viewport.top() <= target.top()
                    && viewport.bottom() >= target.bottom()
                    && viewport.right() >= target.right()
                    && target.size.width >= px(24.),
                "{id} {target:?} {viewport:?}"
            );
        };
        super::visible_turns::wheel_at(win, viewport.center(), 1000.);
        check(win, &first);
        assert!(projects::control_bounds(&view, win, &last).is_none());
        super::visible_turns::wheel_at(win, viewport.center(), -1000.);
        check(win, &last);
        assert!(projects::control_bounds(&view, win, &first).is_none());
        for (name, key) in [
            ("Remove North gallery exhibition plan 0.png", &first),
            ("Remove Lighting plan for the first floor 5.txt", &last),
        ] {
            focus_button(win, name);
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            check(win, key);
        }
    }
}

#[gpui::test]
fn quotes_and_files_leave_the_highlighted_command_in_view(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, MAX_SEND_IMAGES.max(MAX_SEND_DOCUMENTS));
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            for n in 0..6 {
                let text = format!("Passage {n}");
                m.agent.handle_intent(AgentIntent::AddQuote {
                    preview: text.clone(),
                    markdown: text,
                    is_code: false,
                    code_language: None,
                    comment: String::new(),
                });
            }
        });
        w.refresh();
    });
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input("/");
    win.run_until_parked();
    for height in [320., 384., 448., 480., 560., 720., 960.] {
        win.simulate_resize(size(px(360.), px(height)));
        for key in ["up", "down"] {
            win.simulate_keystrokes(key);
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            let chosen = view.read_with(win, |v, cx| {
                let snap = v.model.read(cx).agent.render_snapshot();
                assert_eq!(snap.draft, "/");
                assert_eq!(snap.staged_quotes.len(), 6);
                assert_eq!(snap.staged_documents.len(), MAX_SEND_DOCUMENTS);
                let menu = snap.menu.unwrap();
                let expected = if key == "up" { menu.items.len() - 1 } else { 0 };
                assert_eq!(snap.highlight, expected);
                menu.items[expected].id.clone()
            });
            let composer = win.debug_bounds("composer-surround").unwrap();
            let button = projects::control_bounds(&view, win, &chosen)
                .unwrap_or_else(|| panic!("{height} {chosen} {composer:?}"));
            assert!(
                composer.bottom() <= px(height)
                    && button.top() >= px(0.)
                    && button.bottom() <= composer.top()
                    && button.size.height >= px(24.),
                "{height} {composer:?} {button:?}"
            );
        }
    }
}

#[gpui::test]
fn an_approval_leaves_the_attachments_and_stop_available_with_a_long_draft(cx: &mut TestAppContext) {
    let model = super::review_drawer(cx);
    let request = serde_json::json!({
        "request":"ask","kind":"command","state":"waiting","title":"Run a command","detail":"printf HARBOR",
        "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},
                   {"answer":"no","name":"Reject"}]
    });
    let thread = serde_json::json!({
        "reply":"resumed","thread":"parent","working":true,
        "turns":[{"turn":1,"state":"working","message":"Read map","requests":[request]}]
    });
    model.update(cx, |m, _| {
        m.agent
            .handle_event(crate::agent::wire::parse_agent_event(&thread).unwrap());
        let (target, _) = m.agent.attachment_intake_context();
        m.agent.handle_intent(files(target, MAX_SEND_DOCUMENTS));
        assert_eq!(m.agent.render_snapshot().staged_documents.len(), MAX_SEND_DOCUMENTS);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input(&"Thoughts on the plan.\n".repeat(12));
    win.run_until_parked();
    if projects::control_bounds(&view, win, "review-request").is_some() {
        click_drawer_control(&view, win, "review-request");
    }
    for width in [320., 360., 427., 620.] {
        for height in [
            320., 355., 400., 447., 448., 468., 480., 540., 559., 560., 600., 619., 620., 650., 680., 719., 720., 725.,
            726., 739., 779., 800., 880., 960.,
        ] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let tray = win.debug_bounds("staged-material").unwrap();
            let mut previous = None;
            for control in ["answer:ask:once", "answer:ask:always", "answer:ask:no", "stop", "send"] {
                let b = projects::control_bounds(&view, win, control)
                    .unwrap_or_else(|| panic!("missing {control} at {width} {height}"));
                assert!(
                    b.top() >= px(0.)
                        && b.bottom() <= px(height)
                        && b.left() >= px(0.)
                        && b.right() <= px(width)
                        && b.size.height >= px(24.)
                        && !tray.intersects(&b),
                    "{width} {height} {control} {b:?} {tray:?}"
                );
                if let Some(old) = previous {
                    assert!(!b.intersects(&old), "{control} {b:?} {old:?}");
                }
                previous = Some(b);
            }
        }
    }
}

#[gpui::test]
fn the_docked_drawer_steps_aside_while_the_file_picker_has_the_keyboard(cx: &mut TestAppContext) {
    for popped in [false, true] {
        let (view, win) = composer(cx, 1);
        for button in ["attach-files", "reference-files"] {
            win.update(|_, cx| view.update(cx, |v, _| v.popped = popped));
            click_drawer_control(&view, win, button);
            assert!(win.did_prompt_for_paths());
            win.update(|w, cx| {
                view.read(cx).model.clone().update(cx, |m, _| {
                    m.snapshot.active.address = "picker".into();
                    m.snapshot.active.class = "com.crowbaros.Files".into();
                    m.snapshot.active.output = "Virtual-1".into();
                });
                w.refresh();
            });
            win.run_until_parked();
            assert_eq!(win.debug_bounds("composer-surround").is_some(), popped);
            assert_eq!(projects::control_bounds(&view, win, "send").is_some(), popped);
            win.simulate_path_prompt_response(|_| None);
            win.run_until_parked();
            assert!(win.debug_bounds("composer-surround").is_some());
            win.update(|w, cx| {
                view.read(cx).model.clone().update(cx, |m, _| {
                    assert_eq!(m.agent.current_draft(), "Review ");
                    assert_eq!(m.agent.render_snapshot().staged_images.len(), 1);
                    m.snapshot.active = Default::default();
                });
                assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
            });
        }
    }
}

#[gpui::test]
fn a_new_save_warning_reaches_a_scrolled_tray_once(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, MAX_SEND_DOCUMENTS);
    let area = win.debug_bounds("staged-material").unwrap();
    let at_top = |win: &mut VisualTestContext| view.read_with(win, |v, _| v.quote_tray_scroll().offset().y == px(0.));
    for first in [true, false] {
        super::visible_turns::wheel_at(win, area.center(), -1000.);
        assert!(!at_top(win));
        win.update(|w, cx| {
            view.read(cx).model.clone().update(cx, |m, _| {
                m.agent.handle_event(AgentEvent::DraftStorage {
                    key: None,
                    saved: false,
                });
            });
            w.refresh();
        });
        win.run_until_parked();
        assert_eq!(at_top(win), first);
    }
}
