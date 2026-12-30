// SPDX-License-Identifier: MIT
mod private_input;
use super::super::AgentSurface;
use super::{click_drawer_control, focus_button, new_thread_before_inventory, press_and_hold, projects};
use crate::agent::{
    AgentEvent, AgentIntent, StagedDocument, StagedImage,
    types::{MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES},
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};

pub(super) fn files(target_key: String, count: usize) -> AgentIntent {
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
                        saved: None,
                        access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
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
fn keyboard_removal_of_a_role_preserves_the_equally_named_file_and_composer_focus(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let draft = "Check @\"/work/reviewer\" ";
    win.simulate_input(&format!("{draft}@reviewer"));
    win.run_until_parked();
    model.update(win, |m, _| {
        let saved = serde_json::from_value(json!({"roles":{"work":[{"name":"reviewer","requires":"none"}]}})).unwrap();
        let target = serde_json::from_value(json!({"instance":"work","name":"Work","status":"available","access":"parent","mode":"full-access","models":[{"id":"one","efforts":["high"]}]})).unwrap();
        m.agent.handle_event(AgentEvent::DelegateTargets {
            saved:Some(Box::new(saved)), key:m.agent.state().delegate_targets_key(), targets:vec![target],
            parent_mode:"full-access".into(),capacity:None,
        });
    });
    win.update(|w, _| w.refresh());
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert!(projects::control_bounds(&view, win, "role:reviewer").is_some());
    win.simulate_keystrokes("enter escape");
    win.run_until_parked();
    assert!(projects::control_bounds(&view, win, "role:reviewer").is_some());
    win.simulate_keystrokes("enter enter");
    win.run_until_parked();
    let remove = projects::control_bounds(&view, win, "remove-staged-delegate").unwrap();
    assert!(remove.right() <= win.debug_bounds("composer-surround").unwrap().right());
    focus_button(win, "Remove Role reviewer · work · one · high");
    press_and_hold(win, "enter");
    win.simulate_input("again");
    win.run_until_parked();
    model.read_with(win, |m, _| {
        assert!(m.agent.render_snapshot().staged_delegate.is_none());
        assert_eq!(m.agent.current_draft(), format!("{draft}again"));
        assert!(!m.agent.state().sending());
    });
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
                m.agent
                    .handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                        preview: text.clone(),
                        markdown: text,
                        is_code: false,
                        code_language: None,
                        comment: String::new(),
                        ..Default::default()
                    })));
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
fn a_full_draft_cannot_hide_a_permission_or_send_unseen_files(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for by_key in [true, false] {
        let model = super::child_drawer(cx);
        model.update(cx, |m, _| {
            let event = super::asks::compact_permission(false);
            m.agent
                .handle_event(crate::agent::wire::parse_agent_event(&event).unwrap());
            let (target, _) = m.agent.attachment_intake_context();
            m.agent.handle_intent(files(target, MAX_SEND_DOCUMENTS));
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 133., false, cx));
        win.simulate_resize(size(px(213.), px(133.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let note = "Keep these notes.\n".repeat(8);
        win.simulate_input(&note);
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let command = win.debug_bounds("requested-command").unwrap();
        let first = projects::control_bounds(&view, win, "answer:ask:once").unwrap();
        assert!(
            command.top() >= px(0.) && command.bottom() <= first.top(),
            "{command:?}, {first:?}"
        );
        assert!(projects::control_bounds(&view, win, "send").is_none());
        let review = projects::control_bounds(&view, win, "review-draft").unwrap();
        assert!(review.bottom() <= px(133.) && review.right() <= px(213.));
        if by_key {
            win.simulate_keystrokes("enter");
        } else {
            click_drawer_control(&view, win, "review-draft");
        }
        win.run_until_parked();
        let staged = win.debug_bounds("staged-material").unwrap();
        let heading = projects::control_bounds(&view, win, "pending-ask-toggle:ask").unwrap();
        let send = projects::control_bounds(&view, win, "send").unwrap();
        assert!(
            heading.top() >= px(0.)
                && heading.bottom() <= staged.top()
                && staged.bottom() <= send.top()
                && send.bottom() <= px(133.),
            "{heading:?} {staged:?} {send:?}"
        );
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.render_snapshot().staged_documents.len(), MAX_SEND_DOCUMENTS);
            assert_eq!(m.agent.current_draft(), note);
            assert!(m.agent.pending_ask().unwrap().collapsed);
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
        });
    }
}

#[gpui::test]
fn an_approval_leaves_the_attachments_and_stop_available_with_a_long_draft(cx: &mut TestAppContext) {
    let model = super::child_drawer(cx);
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
fn preparing_a_picked_file_keeps_send_blocked_but_releases_the_drawer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedule.txt");
    std::fs::write(&path, "Monday").unwrap();
    let (view, win) = composer(cx, 0);
    click_drawer_control(&view, win, "attach-files");
    let picking = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.file_picker_open());
    assert!(picking(win));
    win.simulate_path_prompt_response(|_| Some(vec![path]));
    while picking(win) {
        assert!(win.executor().tick());
    }
    let snapshot = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot());
    let preparing = snapshot(win);
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.file_picker_busy()));
    assert_eq!(preparing.send_blocker(), Some("Preparing files…"));
    assert!(preparing.staged_documents.is_empty());
    win.run_until_parked();
    let ready = snapshot(win);
    assert_eq!(ready.send_blocker(), None);
    assert_eq!(ready.staged_documents[0].name, "schedule.txt");
    assert!(!view.read_with(win, |v, cx| v.model.read(cx).agent.file_picker_busy()));
}

#[gpui::test]
fn the_docked_drawer_steps_aside_while_the_file_picker_has_the_keyboard(cx: &mut TestAppContext) {
    for popped in [false, true] {
        let (view, win) = composer(cx, 1);
        for button in ["attach-files", "reference-files"] {
            win.update(|_, cx| view.update(cx, |v, _| v.popped = popped));
            click_drawer_control(&view, win, button);
            assert!(win.did_prompt_for_paths());
            for (class, output, visible) in [
                ("com.crowbaros.Editor", "Virtual-1", true),
                ("com.crowbaros.Files", "Virtual-2", true),
                ("com.crowbaros.Files", "Virtual-1", popped),
                ("com.crowbaros.Editor", "Virtual-1", true),
            ] {
                win.update(|w, cx| {
                    view.read(cx).model.clone().update(cx, |m, _| {
                        m.snapshot.active.address = "active".into();
                        m.snapshot.active.class = class.into();
                        m.snapshot.active.output = output.into();
                    });
                    w.refresh();
                });
                win.run_until_parked();
                assert_eq!(
                    win.debug_bounds("composer-surround").is_some(),
                    visible,
                    "{class} {output}"
                );
                assert_eq!(projects::control_bounds(&view, win, "send").is_some(), visible);
            }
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
fn closing_a_picker_under_the_pointer_does_not_cover_the_new_draft_with_a_tip(cx: &mut TestAppContext) {
    for (button, tip) in [
        ("attach-files", "Tip: Attach files"),
        ("reference-files", "Tip: Insert file paths only"),
    ] {
        let (view, win) = composer(cx, 1);
        let position = projects::control_bounds(&view, win, button).unwrap().center();
        win.simulate_mouse_move(position, None, Default::default());
        projects::show_tip(win);
        assert!(win.debug_bounds(tip).is_some());
        click_drawer_control(&view, win, button);
        win.update(|w, cx| {
            view.read(cx).model.clone().update(cx, |m, _| {
                m.snapshot.active.address = "picker".into();
                m.snapshot.active.class = "com.crowbaros.Files".into();
                m.snapshot.active.output = "Virtual-1".into();
            });
            w.refresh();
        });
        win.run_until_parked();
        assert!(win.debug_bounds("composer-surround").is_none());
        win.simulate_path_prompt_response(|_| None);
        win.run_until_parked();
        win.simulate_mouse_move(position, None, Default::default());
        projects::show_tip(win);
        assert!(win.debug_bounds(tip).is_none(), "{button} on return");
        win.simulate_mouse_move(gpui::point(px(8.), px(12.)), None, Default::default());
        win.run_until_parked();
        win.simulate_mouse_move(position, None, Default::default());
        projects::show_tip(win);
        assert!(win.debug_bounds(tip).is_some(), "{button} after moving");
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

fn passages(view: &Entity<AgentSurface>, win: &mut VisualTestContext, count: usize) -> Vec<u64> {
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            for n in 1..=count {
                let text = format!("Passage {n} {}", "with a long excerpt. ".repeat(14));
                m.agent
                    .handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                        preview: text.clone(),
                        markdown: text,
                        is_code: false,
                        code_language: None,
                        comment: String::new(),
                        ..Default::default()
                    })));
            }
        });
        w.refresh();
    });
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        v.model
            .read(cx)
            .agent
            .render_snapshot()
            .staged_quotes
            .iter()
            .map(|q| q.id)
            .collect()
    })
}

#[gpui::test]
fn editing_a_staged_passage_keeps_the_comment_in_sight(cx: &mut TestAppContext) {
    for height in [320., 385., 480., 720.] {
        let (view, win) = composer(cx, 1);
        click_drawer_control(&view, win, "dismiss-attachment-notice");
        let ids = passages(&view, win, 1);
        win.simulate_resize(size(px(360.), px(height)));
        win.run_until_parked();
        click_drawer_control(&view, win, &format!("staged-quote:{}", ids[0]));
        win.simulate_input("Check the source");
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let area = win.debug_bounds("staged-material").unwrap();
        let field = win.debug_bounds("staged-quote-comment").unwrap();
        assert!(
            area.top() <= field.top() && area.bottom() >= field.bottom(),
            "{height} {field:?} {area:?}"
        );
        let save = win.debug_bounds("staged-quote-open-save").unwrap();
        assert!(
            save.top() >= field.bottom() && save.bottom() <= area.bottom(),
            "{height} {save:?} {area:?}"
        );
        let more = "\nTake a second look at this section.".repeat(11);
        win.simulate_input(&more);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let field = win.debug_bounds("staged-quote-comment").unwrap();
        let area = win.debug_bounds("staged-material").unwrap();
        assert!(
            area.top() <= field.top() && area.bottom() >= field.bottom(),
            "long {height} {field:?} {area:?}"
        );
        win.simulate_keystrokes("enter");
        win.simulate_input("the appendix");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes[0].comment, format!("Check the source{more}"));
            assert_eq!(snap.draft, "Review the appendix");
            assert!(!snap.state.sending());
        });
    }
}

#[gpui::test]
fn reaching_remove_on_a_quote_shows_which_comment_would_go_with_it(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    click_drawer_control(&view, win, "dismiss-attachment-notice");
    let ids = passages(&view, win, 6);
    win.simulate_resize(size(px(360.), px(320.)));
    win.run_until_parked();
    assert_eq!(focus_button(win, "Remove quote 6"), 1);
    let row = projects::control_bounds(&view, win, &format!("staged-quote:{}", ids[5])).unwrap();
    let area = win.debug_bounds("staged-material").unwrap();
    assert!(
        row.top() >= area.top() && row.bottom() <= area.bottom() && row.size.height >= px(48.),
        "{row:?} {area:?}"
    );
}

#[gpui::test]
fn a_quote_removed_among_files_offers_undo_beside_the_message(cx: &mut TestAppContext) {
    for (height, commands) in [(320., true), (320., false), (384., false), (480., false), (720., false)] {
        let (view, win) = composer(cx, MAX_SEND_DOCUMENTS);
        let ids = passages(&view, win, 6);
        if commands {
            win.simulate_keystrokes("ctrl-a");
            win.simulate_input("/");
        }
        win.simulate_resize(size(px(360.), px(height)));
        win.run_until_parked();
        let viewport = win.debug_bounds("staged-material").unwrap();
        if !commands {
            super::visible_turns::wheel_at(win, viewport.center(), -1000.);
        }
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.remove_staged_quotes(
                    AgentIntent::RemoveQuote {
                        id: ids[5],
                        comment: None,
                    },
                    w,
                    cx,
                );
            });
        });
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let undo = win.debug_bounds("staged-quote-undo").unwrap();
        let composer = win.debug_bounds("composer-surround").unwrap();
        assert!(
            composer.top() <= undo.top() && undo.bottom() <= composer.bottom() && undo.size.height >= px(24.),
            "{height} {composer:?} {undo:?}"
        );
        if commands {
            click_drawer_control(&view, win, "staged-quotes-undo");
            win.simulate_keystrokes("escape ctrl-a");
            win.simulate_input("Review ");
        } else {
            assert_eq!(focus_button(win, "Undo removing a quote"), 1);
            press_and_hold(win, "space");
        }
        win.simulate_input("the plan");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes.iter().map(|q| q.id).collect::<Vec<_>>(), ids);
            assert_eq!(snap.removed_quotes, 0);
            assert_eq!(snap.staged_documents.len(), MAX_SEND_DOCUMENTS);
            assert_eq!(snap.draft, "Review the plan");
            assert!(!snap.state.sending());
        });
    }
}

#[gpui::test]
fn focusing_pinned_undo_leaves_the_visible_files_in_place(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, MAX_SEND_DOCUMENTS);
    let ids = passages(&view, win, 4);
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.remove_staged_quotes(
                AgentIntent::RemoveQuote {
                    id: ids[1],
                    comment: None,
                },
                w,
                cx,
            );
        });
    });
    win.run_until_parked();
    let area = win.debug_bounds("staged-material").unwrap();
    super::visible_turns::wheel_at(win, area.center(), -130.);
    let scroll = view.read_with(win, |v, _| v.quote_tray_scroll());
    let before = scroll.offset();
    assert!(before.y < px(0.) && -before.y < scroll.max_offset().y);
    assert_eq!(focus_button(win, "Undo removing a quote"), 1);
    assert_eq!(scroll.offset(), before);
}

#[gpui::test]
fn the_message_can_be_reached_from_either_side_with_tab(cx: &mut TestAppContext) {
    for (first, back) in [("shift-tab", "tab"), ("tab", "shift-tab")] {
        for count in [0, 1, MAX_SEND_DOCUMENTS] {
            let (view, win) = composer(cx, count);
            click_drawer_control(&view, win, "dismiss-attachment-notice");
            if count == 1 {
                passages(&view, win, 1);
            }
            let on_message =
                |win: &mut VisualTestContext| win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w));
            assert!(on_message(win));
            win.simulate_keystrokes(first);
            win.run_until_parked();
            assert!(!on_message(win));
            win.simulate_keystrokes(back);
            win.run_until_parked();
            assert!(on_message(win), "{first} {back} with {count} documents");
            win.simulate_input("this");
            win.run_until_parked();
            view.read_with(win, |v, cx| {
                let snap = v.model.read(cx).agent.render_snapshot();
                assert_eq!(snap.draft, "Review this");
                assert_eq!(snap.staged_documents.len(), count);
                assert!(!snap.state.sending());
            });
        }
    }
}

#[gpui::test]
fn undo_waits_for_the_keyboard_and_never_redirects_enter_to_send(cx: &mut TestAppContext) {
    let other = cx.add_window(|_, _| gpui::EmptyView);
    for (focused, activate) in [(true, true), (true, false), (false, false)] {
        let (view, win) = composer(cx, 1);
        win.update(|w, _| w.activate_window());
        win.run_until_parked();
        let ids = passages(&view, win, 2);
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.remove_staged_quotes(
                    AgentIntent::RemoveQuote {
                        id: ids[1],
                        comment: None,
                    },
                    w,
                    cx,
                );
            });
        });
        win.run_until_parked();
        assert_eq!(focus_button(win, "Undo removing a quote"), 1);
        if !focused {
            win.simulate_keystrokes("shift-tab");
            win.run_until_parked();
        }
        let prior = crowbar_ui::capture_window_tree(win).unwrap().focus;
        win.executor().advance_clock(std::time::Duration::from_secs(7));
        win.run_until_parked();
        assert_eq!(win.debug_bounds("staged-quote-undo").is_some(), focused);
        if activate {
            other.update(win, |_, w, _| w.activate_window()).unwrap();
            win.run_until_parked();
            win.update(|w, _| w.activate_window());
            win.run_until_parked();
            assert!(win.debug_bounds("staged-quote-undo").is_some());
            press_and_hold(win, "enter");
            win.simulate_input("this");
            win.run_until_parked();
            view.read_with(win, |v, cx| {
                let snap = v.model.read(cx).agent.render_snapshot();
                assert_eq!(snap.draft, "Review this");
                assert_eq!(snap.removed_quotes, 0);
                assert_eq!(snap.staged_quotes.len(), 2);
                assert!(!snap.state.sending());
            });
        } else if focused {
            win.simulate_keystrokes("tab");
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            assert_ne!(crowbar_ui::capture_window_tree(win).unwrap().focus, prior);
            assert_eq!(
                view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().removed_quotes),
                0
            );
            assert!(win.debug_bounds("staged-quote-undo").is_none());
            win.simulate_input("this");
            win.run_until_parked();
            view.read_with(win, |v, cx| {
                let snap = v.model.read(cx).agent.render_snapshot();
                assert_eq!(snap.draft, "Review this");
                assert_eq!(snap.staged_quotes.len(), 1);
                assert!(!snap.state.sending());
            });
        } else {
            assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, prior);
        }
    }
}

#[gpui::test]
fn an_open_picture_leaves_room_for_its_comment_and_actions_at_narrow_widths(cx: &mut TestAppContext) {
    for (width, height) in [(320., 320.), (360., 440.), (427., 600.), (760., 480.)] {
        let (view, win) = composer(cx, 0);
        click_drawer_control(&view, win, "dismiss-attachment-notice");
        win.simulate_resize(size(px(width), px(height)));
        let id = win.update(|w, cx| {
            let id = view.read(cx).model.clone().update(cx, |m, _| {
                let target = m.agent.default_global_quote_target().0;
                m.agent
                    .handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                        at: crate::agent::controller::QuoteAt::Chosen(target),
                        preview: String::new(),
                        markdown: String::new(),
                        is_code: false,
                        code_language: None,
                        comment: String::new(),
                        source: None,
                        images: vec![StagedImage {
                            id: 1,
                            mime_type: "image/png".into(),
                            width: 1900,
                            height: 400,
                            label: Some("Panorama".into()),
                            data_base64: "iVBORw0KGgo=".into(),
                            source_path: None,
                        }],
                    })));
                m.agent.render_snapshot().staged_quotes[0].id
            });
            w.refresh();
            id
        });
        win.run_until_parked();
        click_drawer_control(&view, win, &format!("staged-quote:{id}"));
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let field = win.debug_bounds("staged-quote-comment").unwrap();
        let area = win.debug_bounds("staged-material").unwrap();
        assert!(
            field.size.width >= px(128.) && field.right() <= area.right(),
            "{width} {field:?} {area:?}"
        );
        let save = win.debug_bounds("staged-quote-open-save").unwrap();
        assert!(save.right() <= area.right(), "{width} {save:?} {area:?}");
    }
}

#[gpui::test]
fn tab_reaches_folded_quote_actions_without_sending_or_losing_the_draft(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 1);
    let mut ids = passages(&view, win, 6);
    win.simulate_resize(size(px(360.), px(320.)));
    win.run_until_parked();
    for (label, key, id) in [
        ("Show 2 earlier quotes", "enter", "staged-quotes-fold".to_string()),
        ("Edit quote 1", "enter", format!("staged-quote:{}", ids[0])),
        ("Remove quote 2", "space", format!("staged-quote-remove-{}", ids[1])),
        ("Undo removing a quote", "enter", "staged-quotes-undo".into()),
        ("Clear quotes", "space", "staged-quotes-clear".into()),
        ("Undo removing 6 quotes", "space", "staged-quotes-undo".into()),
    ] {
        if label == "Edit quote 1" {
            win.simulate_keystrokes("tab tab");
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focused = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .and_then(|(_, node)| node.label());
            assert_eq!(focused, Some(label));
        } else {
            focus_button(win, label);
        }
        let bounds = projects::control_bounds(&view, win, &id).unwrap_or_else(|| panic!("missing {label}"));
        let composer = win.debug_bounds("composer-surround").unwrap();
        assert!(
            bounds.top() >= composer.top() && bounds.bottom() <= composer.bottom() && bounds.size.height >= px(24.)
        );
        press_and_hold(win, key);
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            let removed = match label {
                "Remove quote 2" => 1,
                "Clear quotes" => 6,
                _ => 0,
            };
            assert_eq!(snap.removed_quotes, removed, "{label}");
            assert_eq!(snap.staged_quotes.len(), 6 - removed, "{label}");
        });
        if label == "Edit quote 1" {
            win.simulate_input("Look here");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            ids[0] = view.read_with(win, |v, cx| {
                let snap = v.model.read(cx).agent.render_snapshot();
                assert!(snap.staged_quotes[0].preview.starts_with("Passage 1 "));
                assert_eq!(snap.staged_quotes[0].comment, "Look here");
                snap.staged_quotes[0].id
            });
        }
    }
    win.simulate_input("the plan");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, "Look here");
        assert_eq!(snap.staged_quotes.iter().map(|q| q.id).collect::<Vec<_>>(), ids);
        assert_eq!(snap.removed_quotes, 0);
        assert_eq!(snap.staged_documents.len(), 1);
        assert_eq!(snap.draft, "Review the plan");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn send_waits_for_the_picker_and_cancel_restores_the_original_message(cx: &mut TestAppContext) {
    for pick in ["attach-files", "reference-files"] {
        for keyboard in [true, false] {
            let (view, win) = composer(cx, 1);
            let can_send = |win: &mut VisualTestContext| {
                let tree = crowbar_ui::capture_window_tree(win).unwrap();
                let send = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.role() == Role::Button && n.label() == Some("Send message"))
                    .unwrap();
                !send.1.is_disabled()
            };
            assert!(can_send(win));
            click_drawer_control(&view, win, pick);
            assert!(win.did_prompt_for_paths());
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            if keyboard {
                win.simulate_keystrokes("enter");
            } else {
                click_drawer_control(&view, win, "send");
            }
            win.run_until_parked();
            let check = |win: &mut VisualTestContext| {
                view.read_with(win, |v, cx| {
                    let snap = v.model.read(cx).agent.render_snapshot();
                    assert_eq!(snap.draft, "Review ", "{pick} {keyboard}");
                    assert!(!snap.checking_start && !snap.state.sending() && snap.state.turns().is_empty());
                    assert_eq!((snap.staged_images.len(), snap.staged_documents.len()), (1, 1));
                });
            };
            check(win);
            assert!(!can_send(win));
            win.simulate_path_prompt_response(|_| None);
            win.run_until_parked();
            assert!(can_send(win));
            check(win);
            win.simulate_input("this");
            win.run_until_parked();
            assert_eq!(
                view.read_with(win, |v, cx| v.model.read(cx).agent.current_draft().to_owned()),
                "Review this"
            );
        }
    }
}

#[gpui::test]
fn pastes_and_typing_keep_input_order_for_both_read_orders(cx: &mut TestAppContext) {
    use std::time::Duration;

    for delays in [[1, 3], [3, 1]] {
        for between in ["", " / "] {
            let (view, win) = composer(cx, 0);
            let snapshot =
                |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot());
            for (words, delay, typing) in [("Gallery", delays[0], between), ("Map", delays[1], " here")] {
                win.update(|_, cx| {
                    view.update(cx, |this, cx| {
                        let (key, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
                        let delay = cx.background_executor().timer(Duration::from_secs(delay));
                        let read = cx.background_executor().spawn(async move {
                            delay.await;
                            Ok(words.as_bytes().to_vec())
                        });
                        this.receive_pasted_text(key, read, cx);
                    });
                });
                win.run_until_parked();
                if !typing.is_empty() {
                    win.simulate_input(typing);
                    win.run_until_parked();
                }
            }
            win.executor().advance_clock(Duration::from_secs(2));
            win.run_until_parked();
            assert_eq!(snapshot(win).send_blocker(), Some("Pasting text…"));
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            win.executor().advance_clock(Duration::from_secs(2));
            win.run_until_parked();
            win.simulate_input(".");
            win.run_until_parked();
            let result = snapshot(win);
            assert_eq!(result.draft, format!("Review Gallery{between}Map here."), "{delays:?}");
            assert_eq!(result.send_blocker(), None);
            assert!(!result.state.sending() && !result.checking_start && result.state.turns().is_empty());
        }
    }
}

#[gpui::test]
fn a_second_paste_landing_does_not_hide_the_first_failure(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (view, win) = composer(cx, 0);
    let snapshot = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot());
    let warning = "The paste timed out. Try again.";
    win.update(|_, cx| {
        view.update(cx, |this, cx| {
            for (seconds, result) in [(1, Err(warning.to_owned())), (2, Ok(b"Map".to_vec()))] {
                let (key, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
                let delay = cx.background_executor().timer(Duration::from_secs(seconds));
                let read = cx.background_executor().spawn(async move {
                    delay.await;
                    result
                });
                this.receive_pasted_text(key, read, cx);
            }
        });
    });
    win.run_until_parked();
    win.executor().advance_clock(Duration::from_secs(3));
    win.run_until_parked();
    let snap = snapshot(win);
    assert_eq!(snap.draft, "Review Map");
    assert_eq!(snap.send_blocker(), None);
    assert_eq!(snap.attachment_notice.as_deref(), Some(warning));
    win.simulate_input(".");
    win.run_until_parked();
    assert_eq!(snapshot(win).attachment_notice.as_deref(), Some("Skipped one folder"));
}

#[gpui::test]
fn typing_after_a_declined_paste_uncovers_the_existing_file_notice(cx: &mut TestAppContext) {
    use std::time::Duration;
    let (view, win) = composer(cx, 1);
    let snapshot = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot());
    let before = snapshot(win);
    assert_eq!(before.attachment_notice.as_deref(), Some("Skipped one folder"));
    win.update(|w, cx| {
        w.focus(&view.read(cx).input.focus_handle(cx), cx);
        view.update(cx, |this, cx| {
            let (key, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
            let delay = cx.background_executor().timer(Duration::from_secs(2));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                Ok(b"Old words".to_vec())
            });
            this.receive_pasted_text(key, read, cx);
        });
    });
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-a");
    win.executor().advance_clock(Duration::from_secs(3));
    win.run_until_parked();
    let snap = snapshot(win);
    assert_eq!(snap.draft, before.draft);
    assert_eq!(
        snap.attachment_notice.as_deref(),
        Some("Couldn’t paste here. Try again.")
    );
    win.simulate_input("Keep this note");
    win.run_until_parked();
    let snap = snapshot(win);
    assert_eq!(snap.draft, "Keep this note");
    assert_eq!(snap.attachment_notice, before.attachment_notice);
    assert!(!snap.state.sending());
    assert_eq!((snap.staged_images.len(), snap.staged_documents.len()), (1, 1));
}

#[gpui::test]
fn a_stalled_text_paste_keeps_enter_from_sending_half_a_message(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    click_drawer_control(&view, win, "dismiss-attachment-notice");
    win.update(|_, cx| {
        view.update(cx, |this, cx| {
            let (key, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
            let stalled = cx.background_executor().spawn(std::future::pending());
            this.receive_pasted_text(key, stalled, cx);
        });
    });
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let snapshot = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot());
    let snap = snapshot(win);
    assert!(!snap.state.sending() && !snap.checking_start && snap.state.turns().is_empty());
    assert_eq!(snap.send_blocker(), Some("Pasting text…"));
    assert!(
        crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Status && node.label() == Some("Pasting text…"))
    );
    win.simulate_input("this");
    win.run_until_parked();
    win.executor().advance_clock(std::time::Duration::from_secs(31));
    win.run_until_parked();
    let snap = snapshot(win);
    assert_eq!(snap.send_blocker(), None);
    assert!(
        snap.attachment_notice
            .is_some_and(|notice| notice.contains("timed out"))
    );
    assert_eq!(snap.draft, "Review this");
    assert!(!snap.state.sending() && snap.state.turns().is_empty());
    win.simulate_input(" instead");
    win.run_until_parked();
    let snap = snapshot(win);
    assert_eq!(snap.draft, "Review this instead");
    assert!(snap.attachment_notice.is_none());
}

#[gpui::test]
fn a_stalled_file_paste_releases_send_with_a_visible_notice(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 1);
    click_drawer_control(&view, win, "dismiss-attachment-notice");
    win.update(|_, cx| {
        view.update(cx, |this, cx| {
            let (key, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
            let stalled = cx.background_executor().spawn(std::future::pending());
            this.receive_pasted_files(key, stalled, cx);
        });
    });
    win.run_until_parked();
    let snapshot = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot());
    for width in [320., 360., 427., 580., 760.] {
        win.simulate_resize(size(px(width), px(320.)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Status && node.label() == Some("Preparing files…"))
        );
        let send = projects::control_bounds(&view, win, "send").unwrap();
        assert!(send.right() <= px(width) && send.bottom() <= px(320.));
        assert_eq!(snapshot(win).send_blocker(), Some("Preparing files…"));
    }
    win.simulate_keystrokes("enter");
    win.simulate_input("this");
    win.run_until_parked();
    win.executor().advance_clock(std::time::Duration::from_secs(31));
    win.run_until_parked();
    let snap = snapshot(win);
    assert_eq!(snap.intake_progress, None);
    assert_eq!(snap.send_blocker(), None);
    assert!(
        snap.attachment_notice
            .is_some_and(|notice| notice.contains("timed out"))
    );
    assert_eq!(snap.draft, "Review this");
    assert!(!snap.state.sending() && snap.state.turns().is_empty());
}

#[gpui::test]
fn tab_in_an_open_quote_keeps_the_comment_separate_until_an_action_is_chosen(cx: &mut TestAppContext) {
    for (label, steps, key) in [
        ("Save", 1, "enter"),
        ("Cancel", 2, "enter"),
        ("Remove quote", 3, "space"),
    ] {
        let (view, win) = composer(cx, 0);
        win.update(|w, _| w.activate_window());
        win.run_until_parked();
        click_drawer_control(&view, win, "dismiss-attachment-notice");
        let ids = passages(&view, win, 2);
        win.simulate_resize(size(px(360.), px(320.)));
        win.run_until_parked();
        click_drawer_control(&view, win, &format!("staged-quote:{}", ids[0]));
        let comment = "A note for the first passage.\n".repeat(11);
        win.simulate_input(&comment);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert_eq!(focus_button(win, label), steps);
        let area = win.debug_bounds("staged-material").unwrap();
        let buttons = win.debug_bounds("staged-quote-open-save").unwrap();
        assert!(buttons.top() >= area.top() && buttons.bottom() <= area.bottom());
        view.read_with(win, |v, cx| {
            assert_eq!(v.quote_editing_id(), Some(ids[0]));
            assert!(
                v.model.read(cx).agent.render_snapshot().staged_quotes[0]
                    .comment
                    .is_empty()
            );
        });
        for _ in 0..steps {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
        }
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        let field = win.debug_bounds("staged-quote-comment").unwrap();
        assert!(area.top() <= field.top() && field.bottom() <= area.bottom());
        assert_eq!(focus_button(win, label), steps);
        press_and_hold(win, key);
        win.simulate_input("notes");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert!(!v.has_quote_popover());
            assert_eq!(snap.draft, "Review notes");
            assert!(!snap.state.sending());
            assert_eq!(snap.staged_quotes.last().unwrap().id, ids[1]);
            assert_eq!(snap.staged_quotes.len(), if label == "Remove quote" { 1 } else { 2 });
            assert_eq!(
                snap.staged_quotes[0].comment,
                if label == "Save" { comment.as_str() } else { "" }
            );
        });
    }
}

#[gpui::test]
fn clicking_cancel_on_a_quote_discards_the_edit_and_leaves_the_message_ready(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    click_drawer_control(&view, win, "dismiss-attachment-notice");
    let ids = passages(&view, win, 1);
    click_drawer_control(&view, win, &format!("staged-quote:{}", ids[0]));
    win.simulate_input("Draft correction");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(win);
    assert!(tree.find(Role::Button, "Cancel").is_some());
    click_drawer_control(&view, win, "staged-quote-open-cancel");
    win.simulate_input("the original");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(!v.has_quote_popover());
        assert_eq!(snap.draft, "Review the original");
        assert_eq!(snap.staged_quotes[0].id, ids[0]);
        assert!(snap.staged_quotes[0].comment.is_empty());
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn undo_recovers_the_comment_visible_when_removing_quotes(cx: &mut TestAppContext) {
    for (button, retained) in [("staged-quote-open-remove", 1), ("staged-quotes-clear", 0)] {
        let (view, win) = composer(cx, 0);
        win.update(|w, _| w.activate_window());
        win.run_until_parked();
        click_drawer_control(&view, win, "dismiss-attachment-notice");
        let ids = passages(&view, win, 2);
        click_drawer_control(&view, win, &format!("staged-quote:{}", ids[0]));
        win.simulate_input("Keep the title short.");
        click_drawer_control(&view, win, button);
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes.len(), retained, "{button}");
            assert_eq!(snap.removed_quotes, 2 - retained);
        });
        click_drawer_control(&view, win, "staged-quotes-undo");
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes.len(), 2);
            assert_eq!(snap.staged_quotes[0].comment, "Keep the title short.", "{button}");
            assert_ne!(snap.staged_quotes[0].id, ids[0]);
            assert_eq!(snap.staged_quotes[1].id, ids[1]);
            assert_eq!(snap.draft, "Review ");
            assert!(!snap.state.sending());
        });
    }
}

#[gpui::test]
fn a_staged_comment_is_kept_only_on_leaving_the_card_or_saving(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    click_drawer_control(&view, win, "dismiss-attachment-notice");
    let ids = passages(&view, win, 2);
    click_drawer_control(&view, win, &format!("staged-quote:{}", ids[0]));
    win.simulate_input("Check the date.");
    assert_eq!(focus_button(win, "Cancel"), 2);
    view.read_with(win, |v, cx| {
        assert_eq!(v.quote_editing_id(), Some(ids[0]));
        assert!(
            v.model.read(cx).agent.render_snapshot().staged_quotes[0]
                .comment
                .is_empty()
        );
    });
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    win.simulate_input("the plan");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(!v.has_quote_popover());
        assert_eq!(snap.staged_quotes[0].comment, "Check the date.");
        assert_eq!(snap.staged_quotes[1].id, ids[1]);
        assert_eq!(snap.draft, "Review the plan");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn a_delayed_key_never_enters_the_draft_while_typing_continues(cx: &mut TestAppContext) {
    use crate::agent::{CommandSender, types::AgentCommand};

    let (view, win) = composer(cx, 0);
    let (tx, sent) = CommandSender::capture_commands();
    win.update(|_, cx| {
        let model = view.read(cx).model.clone();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
    });
    let key = format!("ghp_{}", "a".repeat(36));
    let words = format!("EXAMPLE_KEY={key}\nKeep these notes.");
    win.update(|_, cx| {
        view.update(cx, |this, cx| {
            let (owner, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
            let delay = cx.background_executor().timer(std::time::Duration::from_secs(1));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                Ok(words.into_bytes())
            });
            this.receive_pasted_text(owner, read, cx);
        });
    });
    win.simulate_input("while waiting");
    win.executor().advance_clock(std::time::Duration::from_secs(2));
    win.run_until_parked();
    win.simulate_input(" and choosing");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(!snap.draft.contains(&key));
        assert_eq!(snap.draft, "Review while waiting and choosing");
        assert!(snap.send_blocker().is_some());
    });
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(!format!("{:?}", tree.nodes).contains(&key));
    focus_button(win, "Keep private");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(!snap.draft.contains(&key));
        assert!(snap.draft.contains("EXAMPLE_KEY"));
        assert!(snap.draft.ends_with("Keep these notes.while waiting and choosing"));
        assert!(snap.send_blocker().is_none());
        assert_eq!(snap.staged_secrets[0].name, "EXAMPLE_KEY");
    });
    assert!(!sent.try_iter().any(|cmd| matches!(cmd, AgentCommand::Send { .. })));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let mut messages = sent.try_iter().filter(|cmd| matches!(cmd, AgentCommand::Send { .. }));
    let message = messages.next().unwrap();
    assert!(!format!("{message:?}").contains(&key));
    assert!(messages.next().is_none());
    let AgentCommand::Send { text, secrets, .. } = message else {
        unreachable!()
    };
    assert_eq!(
        text,
        "Review EXAMPLE_KEY=[private]\nKeep these notes.while waiting and choosing"
    );
    assert!(secrets["EXAMPLE_KEY"].as_str() == key);
    projects::deliver(&view, win, serde_json::json!({"reply":"sent","thread":"t-1","turn":1}));
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_secrets.is_empty());
        assert!(snap.draft.is_empty());
        assert!(!format!("{snap:?}").contains(&key));
    });
}
