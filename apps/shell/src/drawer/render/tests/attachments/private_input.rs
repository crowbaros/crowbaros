// SPDX-License-Identifier: MIT
use super::*;
use gpui::{ClipboardItem, Window};

fn frame(win: &mut VisualTestContext) {
    win.run_until_parked();
    win.update(Window::simulate_next_frame);
    win.run_until_parked();
}

fn focused(win: &mut VisualTestContext, name: &str) {
    frame(win);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let current = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(current.1.label(), Some(name), "{:?}", current.1.role());
}

fn hidden(view: &Entity<AgentSurface>, win: &mut VisualTestContext, sample: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(!tree.nodes.iter().any(|(_, n)| {
        [n.label(), n.description(), n.value()]
            .into_iter()
            .flatten()
            .any(|s| s.contains(sample))
    }));
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(!format!("{agent:?} {:?}", agent.render_snapshot()).contains(sample));
        assert!(!v.input.read(cx).text().contains(sample));
    });
}

fn paste(win: &mut VisualTestContext, text: &str) {
    win.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned())));
    win.simulate_keystrokes("ctrl-v");
    frame(win);
}

#[gpui::test]
fn both_entry_points_open_the_same_masked_form_and_leave_a_keyboard_removable_chip(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    for from_menu in [true, false] {
        let (view, win) = composer(cx, 0);
        if from_menu {
            focus_button(win, "Attach");
            win.simulate_keystrokes("enter");
            focused(win, "Attach files");
            win.simulate_keystrokes("down down");
            focused(win, "Add a secret");
            win.simulate_keystrokes("space");
        } else {
            win.simulate_keystrokes("ctrl-a");
            win.simulate_input("/secret");
            frame(win);
            win.simulate_keystrokes("enter");
        }
        focused(win, "Public name");
        let fields = view.read_with(win, |v, _| v.named_form().unwrap().form.inputs.clone());
        win.update(|_, cx| {
            assert!(!fields[0].read(cx).is_masked());
            assert!(fields[1].read(cx).is_masked());
        });
        win.simulate_input("EXAMPLE_KEY");
        win.simulate_keystrokes("enter");
        focused(win, "Secret value");
        let sample = "dummy-only-example";
        win.simulate_input(sample);
        frame(win);
        hidden(&view, win, sample);
        win.simulate_keystrokes("tab");
        focused(win, "Cancel");
        win.simulate_keystrokes("tab");
        focused(win, "Add secret");
        press_and_hold(win, "enter");
        frame(win);
        win.update(|w, cx| {
            assert!(fields.iter().all(|field| field.read(cx).is_empty()));
            assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
        });
        hidden(&view, win, sample);
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_secrets.len(), 1);
            assert_eq!(snap.staged_secrets[0].name, "EXAMPLE_KEY");
            assert_eq!(snap.draft, if from_menu { "Review " } else { "" });
            assert!(!snap.state.sending());
        });
        assert!(projects::has(win, Role::Group, "Secret · EXAMPLE_KEY"));
        focus_button(win, "Remove secret EXAMPLE_KEY");
        press_and_hold(win, "space");
        win.simulate_input("more");
        frame(win);
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert!(snap.staged_secrets.is_empty());
            assert!(snap.draft.ends_with("more"));
        });
    }
}

#[gpui::test]
fn clicking_an_inline_secret_suggestion_focuses_the_public_name(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    let (view, win) = composer(cx, 0);
    win.simulate_input("/sec here");
    win.simulate_keystrokes("left left left left left");
    frame(win);
    click_drawer_control(&view, win, "command:secret");
    focused(win, "Public name");
    win.simulate_input("Example");
    win.simulate_keystrokes("enter");
    focused(win, "Secret value");
    win.simulate_keystrokes("escape");
    frame(win);
    win.update(|w, cx| {
        let input = view.read(cx).input.read(cx);
        assert_eq!(input.text(), "Review  here");
        assert!(input.focus_handle(cx).is_focused(w));
    });
}

#[gpui::test]
fn a_short_form_keeps_cancel_and_add_in_reach_and_escape_clears_both_fields(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    for (width, height) in [(320., 320.), (360., 480.), (427., 720.)] {
        let (view, win) = composer(cx, 0);
        win.simulate_resize(size(px(width), px(height)));
        frame(win);
        click_drawer_control(&view, win, "attach-menu");
        click_drawer_control(&view, win, "add-secret");
        focused(win, "Public name");
        win.simulate_input("Service");
        win.simulate_keystrokes("tab");
        focused(win, "Secret value");
        win.simulate_input("value-for-testing");
        frame(win);
        let fields = view.read_with(win, |v, _| v.named_form().unwrap().form.inputs.clone());
        for control in ["secret-value", "cancel-secret", "confirm-secret"] {
            let bounds = projects::control_bounds(&view, win, control).unwrap();
            assert!(
                bounds.left() >= px(0.)
                    && bounds.right() <= px(width)
                    && bounds.top() >= px(0.)
                    && bounds.bottom() <= px(height),
                "{control} {bounds:?}"
            );
        }
        win.simulate_keystrokes("escape");
        frame(win);
        win.update(|w, cx| {
            assert!(fields.iter().all(|field| field.read(cx).is_empty()));
            assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
        });
        view.read_with(win, |v, cx| {
            assert!(v.model.read(cx).agent.render_snapshot().staged_secrets.is_empty());
        });
    }
}

#[gpui::test]
fn only_an_explicit_text_choice_puts_a_detected_key_in_the_draft(cx: &mut TestAppContext) {
    for choice in ["Keep private", "Paste as text", "Cancel paste"] {
        let (view, win) = composer(cx, 0);
        let key = format!("ghp_{}", "a".repeat(36));
        paste(win, &key);
        hidden(&view, win, &key);
        win.simulate_input("notes");
        frame(win);
        hidden(&view, win, &key);
        win.simulate_keystrokes("tab");
        focused(win, "Keep private");
        match choice {
            "Keep private" => win.simulate_keystrokes("space"),
            "Paste as text" => {
                win.simulate_keystrokes("tab");
                focused(win, "Paste as text");
                win.simulate_keystrokes("enter");
            }
            _ => win.simulate_keystrokes("escape"),
        }
        frame(win);
        if choice != "Paste as text" {
            hidden(&view, win, &key);
        }
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_secrets.len(), usize::from(choice == "Keep private"));
            if choice == "Paste as text" {
                assert_eq!(snap.draft, format!("Review {key}notes"));
            } else {
                assert_eq!(snap.draft, "Review notes");
            }
            assert!(snap.intake_progress.is_none());
            assert!(v.private_entry().is_none());
        });
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    }
}

#[gpui::test]
fn tab_reaches_the_key_choice_before_it_can_indent_a_list_item(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    let key = format!("ghp_{}", "a".repeat(36));
    paste(win, "\n- First\n- Second");
    paste(win, &key);
    win.simulate_keystrokes("tab");
    focused(win, "Keep private");
    win.simulate_keystrokes("escape");
    frame(win);
    hidden(&view, win, &key);
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.current_draft(), "Review \n- First\n- Second");
    });
}

#[gpui::test]
fn stop_while_the_clipboard_is_still_reading_discards_the_unseen_choice(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    let key = format!("ghp_{}", "a".repeat(36));
    let pasted = key.clone().into_bytes();
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let (owner, _) = v.model.update(cx, |m, _| m.agent.attachment_intake_context());
            let delay = cx.background_executor().timer(std::time::Duration::from_secs(1));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                Ok(pasted)
            });
            v.receive_pasted_text(owner, read, cx);
            v.dispatch_intent(AgentIntent::StopAllFromMark, w, cx);
        });
    });
    win.executor().advance_clock(std::time::Duration::from_secs(2));
    frame(win);
    hidden(&view, win, &key);
    view.read_with(win, |v, cx| {
        assert!(v.private_entry().is_none());
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.draft, "Review ");
        assert!(snap.staged_secrets.is_empty());
        assert!(snap.intake_progress.is_none());
    });
}

#[gpui::test]
fn stop_retires_an_offer_and_makes_a_staged_secret_require_reentry(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    let (view, win) = composer(cx, 0);
    let key = format!("ghp_{}", "a".repeat(36));
    paste(win, &key);
    click_drawer_control(&view, win, "keep-private");
    paste(win, &key);
    win.update(|w, cx| {
        view.update(cx, |v, cx| v.dispatch_intent(AgentIntent::StopAllFromMark, w, cx));
    });
    frame(win);
    hidden(&view, win, &key);
    view.read_with(win, |v, cx| {
        assert!(v.private_entry().is_none());
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_secrets[0].missing);
        assert!(snap.send_blocker().is_some());
    });
    focus_button(win, "Add GitHub key again");
    win.simulate_keystrokes("enter");
    focused(win, "Secret value");
    win.simulate_input("dummy-replacement");
    win.simulate_keystrokes("enter");
    frame(win);
    hidden(&view, win, "dummy-replacement");
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.staged_secrets.len(), 1);
        assert!(!snap.staged_secrets[0].missing);
        assert!(snap.send_blocker().is_none());
    });
}

#[gpui::test]
fn ordinary_text_pastes_immediately_and_a_stale_selection_cannot_stage_part_of_a_private_batch(
    cx: &mut TestAppContext,
) {
    let (view, win) = composer(cx, 0);
    paste(win, "ordinary notes");
    let key = format!("ghp_{}", "a".repeat(36));
    paste(win, &format!("TOKEN={key}\nextra"));
    win.simulate_keystrokes("left");
    click_drawer_control(&view, win, "keep-private");
    frame(win);
    hidden(&view, win, &key);
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_secrets.is_empty());
        assert_eq!(snap.draft, "Review ordinary notes");
        assert!(snap.attachment_notice.is_some());
    });
}

#[gpui::test]
fn private_draft_edits_and_overlapping_pastes_never_repeat_a_staged_value(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::SecretValue;
    let sample = "dummy-example";
    let key = format!("ghp_{}", "a".repeat(36));
    for kind in ["mixed", "ordinary", "typed", "boundary", "late", "explicit"] {
        let (view, win) = composer(cx, 0);
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.dispatch_intent(
                    AgentIntent::StageSecrets([("Password".into(), SecretValue::new(sample))].into()),
                    w,
                    cx,
                )
            });
        });
        frame(win);
        let mut expected = String::from("Review ");
        match kind {
            "mixed" | "explicit" => {
                paste(win, &format!("KEY={key}\r\nPASSWORD={sample}"));
                click_drawer_control(
                    &view,
                    win,
                    if kind == "mixed" {
                        "keep-private"
                    } else {
                        "paste-as-text"
                    },
                );
            }
            "typed" => win.simulate_input(sample),
            "boundary" => {
                win.simulate_input("dummy-");
                expected.push_str("dummy-");
                paste(win, &format!("example\nKEY={key}"));
                click_drawer_control(&view, win, "keep-private");
            }
            "late" => {
                win.update(|_, cx| {
                    view.update(cx, |v, cx| {
                        let (owner, _) = v.model.update(cx, |m, _| m.agent.attachment_intake_context());
                        let delay = cx.background_executor().timer(std::time::Duration::from_secs(1));
                        let read = cx.background_executor().spawn(async move {
                            delay.await;
                            Ok(b"dummy-".to_vec())
                        });
                        v.receive_pasted_text(owner, read, cx);
                    });
                });
                win.simulate_input("example");
                expected.push_str("example");
                win.executor().advance_clock(std::time::Duration::from_secs(2));
            }
            _ => paste(win, sample),
        }
        frame(win);
        hidden(&view, win, sample);
        hidden(&view, win, &key);
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.draft, expected, "{kind}");
            assert_eq!(snap.staged_secrets.len(), 1, "{kind}");
            assert!(snap.attachment_notice.is_some(), "{kind}");
            assert!(v.private_entry().is_none());
        });
    }
}

#[gpui::test]
fn private_draft_attachment_names_cannot_repeat_a_staged_value_in_accessible_actions(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    let sample = "dummy-example";
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch_intent(
                AgentIntent::StageSecrets(
                    [("Service".into(), crowbar_protocol::lever::SecretValue::new(sample))].into(),
                ),
                w,
                cx,
            );
            let (owner, _) = v.model.update(cx, |m, _| m.agent.attachment_intake_context());
            let mut staged = files(owner, 1);
            let AgentIntent::StageAttachments { images, documents, .. } = &mut staged else {
                unreachable!()
            };
            images[0].label = Some(format!("{sample}.png"));
            documents[0].name = format!("{sample}.txt");
            v.dispatch_intent(staged, w, cx);
        });
    });
    frame(win);
    hidden(&view, win, sample);
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_documents.is_empty() && snap.staged_images.is_empty());
        assert!(snap.attachment_notice.is_some());
        assert_eq!(snap.staged_secrets.len(), 1);
    });
}

#[gpui::test]
fn a_key_completed_by_paste_keeps_later_typing_out_of_the_attached_value(cx: &mut TestAppContext) {
    for (prefix, body, typed) in [("sk_test_", 24, false), ("sk_test_", 24, true), ("ghp_", 36, true)] {
        let (view, win) = composer(cx, 0);
        let tail = "a".repeat(body);
        let key = format!("{prefix}{tail}");
        let clipboard = if typed {
            win.simulate_input(&format!("TOKEN={prefix}"));
            tail.into_bytes()
        } else {
            key.clone().into_bytes()
        };
        win.update(|_, cx| {
            view.update(cx, |v, cx| {
                let (owner, _) = v.model.update(cx, |m, _| m.agent.attachment_intake_context());
                let delay = cx.background_executor().timer(std::time::Duration::from_secs(1));
                let read = cx.background_executor().spawn(async move {
                    delay.await;
                    Ok(clipboard)
                });
                v.receive_pasted_text(owner, read, cx);
            });
        });
        win.simulate_input("notes");
        win.executor().advance_clock(std::time::Duration::from_secs(2));
        frame(win);
        hidden(&view, win, &key);
        let exact = view.read_with(win, |v, _| {
            matches!(&v.private_entry().unwrap().panel, crate::drawer::Panel::Paste(choice)
            if choice.offer.single_value() == Some(key.as_str()))
        });
        click_drawer_control(&view, win, "keep-private");
        frame(win);
        hidden(&view, win, &key);
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            let expected = if typed {
                "Review TOKEN=[private]notes"
            } else {
                "Review notes"
            };
            assert_eq!(agent.current_draft(), expected);
            assert!(exact && agent.check_public_text(&key).is_err());
            assert_eq!(
                agent.staged_secrets()[0].name,
                if typed { "TOKEN" } else { "Stripe key" }
            );
        });
    }
}

#[gpui::test]
fn private_draft_paste_checks_a_key_partly_typed_before_or_during_the_read(cx: &mut TestAppContext) {
    let tail = "a".repeat(36);
    let key = format!("ghp_{tail}");
    for how in ["prefix", "delayed", "explicit", "cancel"] {
        let (view, win) = composer(cx, 0);
        paste(win, "\nTOKEN=");
        if how == "delayed" {
            win.update(|_, cx| {
                view.update(cx, |v, cx| {
                    let (owner, _) = v.model.update(cx, |m, _| m.agent.attachment_intake_context());
                    let delay = cx.background_executor().timer(std::time::Duration::from_secs(1));
                    let read = cx.background_executor().spawn(async move {
                        delay.await;
                        Ok(b"ghp_".to_vec())
                    });
                    v.receive_pasted_text(owner, read, cx);
                });
            });
            win.simulate_input(&tail);
            win.executor().advance_clock(std::time::Duration::from_secs(2));
            frame(win);
        } else {
            win.simulate_input("ghp_");
            paste(win, &tail);
        }
        hidden(&view, win, &key);
        assert!(view.read_with(win, |v, _| v.private_entry().is_some()));
        win.simulate_input(" notes");
        frame(win);
        match how {
            "explicit" => click_drawer_control(&view, win, "paste-as-text"),
            "cancel" => win.simulate_keystrokes("escape"),
            _ => click_drawer_control(&view, win, "keep-private"),
        }
        frame(win);
        if how != "explicit" {
            hidden(&view, win, &key);
        }
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert!(v.private_entry().is_none());
            match how {
                "explicit" => assert_eq!(snap.draft, format!("Review \nTOKEN={key} notes")),
                "cancel" => assert_eq!(snap.draft, "Review \nTOKEN=ghp_ notes"),
                _ => {
                    assert_eq!(snap.draft, "Review \nTOKEN=[private] notes", "{how}");
                    assert_eq!(snap.staged_secrets[0].name, "TOKEN");
                }
            }
        });
    }
}

#[gpui::test]
fn private_draft_a_paste_elsewhere_does_not_reoffer_a_key_already_pasted_as_text(cx: &mut TestAppContext) {
    let (view, win) = composer(cx, 0);
    let key = format!("ghp_{}", "a".repeat(36));
    paste(win, &key);
    click_drawer_control(&view, win, "paste-as-text");
    paste(win, "\nMore notes");
    view.read_with(win, |v, cx| {
        assert!(v.private_entry().is_none());
        assert_eq!(
            v.model.read(cx).agent.current_draft(),
            format!("Review {key}\nMore notes")
        );
    });
}
