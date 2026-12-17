use super::*;

#[test]
fn replay_and_identical_item_ids_in_two_sessions_do_not_mix() {
    let mut p = Protocol::default();
    let change = |path: &str| json!({"type":"fileChange","id":"x","changes":[{"path":path}]});
    p.item("main", false, &change("one"), false);
    p.item("child", true, &change("two"), false);
    p.item("child", true, &change("two"), true);
    p.item("child", true, &change("two"), true);
    assert_eq!(p.events.len(), 3);
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[&("main".into(), "x".into())][0]["path"], "one");
}

#[test]
fn a_failed_start_drops_the_launch_choices_before_the_session_is_used_again() {
    for work in [
        Work::Open {
            turn: 1,
            servers: Vec::new(),
            recovered: false,
        },
        Work::CheckPrompt(PromptCheck {
            turn: 1,
            require_review_access: false,
        }),
        Work::Send {
            message: "Read this".into(),
            input: json!([]),
            require_review_access: false,
        },
    ] {
        let sending = matches!(work, Work::Send { .. });
        let mut p = Protocol {
            turn: sending.then_some(1),
            work: Some(work),
            launch: Some(LaunchSession {
                mode: "read-only".into(),
                model: "writer".into(),
                effort: Some("high".into()),
                configured_access: false,
            }),
            ..Default::default()
        };
        p.fail("Could not start");
        if sending {
            assert!(matches!(
                p.events.as_slice(),
                [Event::PromptFinished {
                    turn: 1,
                    outcome: TurnOutcome::Failed(_),
                    ..
                }]
            ));
        } else {
            assert!(matches!(p.events.as_slice(), [Event::SessionFailed { turn: 1, .. }]));
        }
        assert!(p.launch.is_none());
    }
}

#[test]
fn losing_the_turn_withdraws_an_unanswered_request_once() {
    let mut p = Protocol {
        turn: Some(1),
        ..Default::default()
    };
    p.offer_recovery();
    p.finish(TurnOutcome::Stopped);
    p.finish(TurnOutcome::Done);
    assert!(p.requests.is_empty());
    assert!(matches!(
        p.events.as_slice(),
        [
            Event::PermissionRequested { handle: 1, .. },
            Event::PermissionWithdrawn { handle: 1 },
            Event::PromptFinished {
                turn: 1,
                outcome: TurnOutcome::Stopped,
                ..
            }
        ]
    ));
}
