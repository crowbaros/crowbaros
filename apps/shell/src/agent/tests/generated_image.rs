use super::*;
use crate::agent::{AgentController, AgentEffect, AgentIntent, ThreadAction, connected_controller};
use crowbar_protocol::lever::{GeneratedImageLaunchStatus, GeneratedImageTarget, OpenGeneratedImage};
use serde_json::{Value, json};

fn image_act() -> Value {
    json!({
        "act":"act-image", "kind":"generate_image", "title":"Generate image", "state":"done", "order":4,
        "generated_image": {
            "id":"image-sunset", "mime_type":"image/jpeg", "width":1536, "height":1024,
            "source":{"provider":"Studio"}, "model":"illustrator", "thumbnail_base64":"cG5n"
        }
    })
}

pub(super) fn completed_act() -> Act {
    parse_turn(&json!({"turn":1,"message":"Draw","acts":[image_act()]}))
        .unwrap()
        .acts
        .remove(0)
}

fn action(thread: &str, id: &str, target: GeneratedImageTarget) -> AgentIntent {
    AgentIntent::Action(ThreadAction::OpenGeneratedImage(OpenGeneratedImage {
        thread: thread.into(),
        id: id.into(),
        target,
    }))
}

fn start_launch(ctrl: &mut AgentController, target: GeneratedImageTarget) -> Instant {
    let effects = ctrl.handle_intent(action("thread", "image-sunset", target));
    effects
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::OpenGeneratedImage { request, started }) => {
                assert_eq!(request.thread, "thread");
                assert_eq!(request.id, "image-sunset");
                assert_eq!(request.target, target);
                Some(started)
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn generated_images_are_visible_once_in_order_through_live_delivery_resume_and_collapsed_work() {
    let mut event = image_act();
    event["event"] = json!("act");
    event["thread"] = json!("thread");
    event["turn"] = json!(1);
    let Some(AgentEvent::Act { act, .. }) = parse_agent_event(&event) else {
        panic!("missing act")
    };
    assert_eq!(act, completed_act());
    assert!(act.generated_image.is_some());
    assert!(!serde_json::to_string(&act).unwrap().contains("cG5n"));
    for (key, value) in [("state", "working"), ("state", "failed"), ("kind", "ordinary")] {
        let mut invalid = event.clone();
        invalid[key] = json!(value);
        assert!(matches!(parse_agent_event(&invalid), Some(AgentEvent::Act{act,..}) if act.generated_image.is_none()));
    }
    for at in [None, Some(0)] {
        let mut image = image_act();
        image["at"] = json!(at);
        let turn = parse_turn(&json!({
            "turn":1,"state":"working","message":"Draw","answer":"Done.",
            "acts":[{"act":"before","order":2,"at":at,"state":"done"},image,{"act":"after","order":5,"at":at,"state":"done"}]
        })).unwrap();
        for timeline in [
            turn.timeline(),
            turn.timeline_settled(turn.live_footer().as_ref(), None),
        ] {
            assert!(matches!(timeline.as_slice(), [
                TimelineItem::WorkBurst{key:start,..}, TimelineItem::GeneratedImage(card),
                TimelineItem::WorkBurst{key:end,..}, TimelineItem::Prose("Done.")
            ] if start == "burst:before" && card.image.id == "image-sunset" && end == "burst:after"));
        }
    }
}

#[test]
fn generated_image_feedback_tracks_the_current_attempt_and_only_the_card_that_started_it() {
    for subagent in [false, true] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("thread".into())));
        let mut turn = json!({"turn":1, "message":"Draw", "state":"done"});
        if subagent {
            turn["subagents"] = json!([{"subagent":"helper","title":"Helper","state":"done","acts":[image_act()]}]);
        } else {
            turn["acts"] = json!([image_act()]);
        }
        ctrl.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"thread","turns":[turn]})).unwrap());
        let state = |ctrl: &AgentController| {
            let turn = &ctrl.state().turns()[0];
            let act = if subagent {
                &turn.subagents[0].acts[0]
            } else {
                &turn.acts[0]
            };
            act.generated_image.as_ref().unwrap().launch
        };
        let result = |started, status| AgentEvent::GeneratedImageLaunch {
            thread: "thread".into(),
            id: "image-sunset".into(),
            started,
            status,
        };
        let open = |thread, id| action(thread, id, GeneratedImageTarget::Viewer);
        let refused = |effects: Vec<AgentEffect>| {
            assert!(!effects.iter().any(|effect| matches!(
                effect,
                AgentEffect::SendLeverCommand(AgentCommand::OpenGeneratedImage { .. })
            )));
        };
        refused(ctrl.handle_intent(open("other", "image-sunset")));
        refused(ctrl.handle_intent(open("thread", "unknown")));
        let first = start_launch(&mut ctrl, GeneratedImageTarget::Viewer);
        refused(ctrl.handle_intent(open("thread", "image-sunset")));
        assert_eq!(state(&ctrl), ImageLaunch::Opening(first));
        ctrl.handle_event(result(first, GeneratedImageLaunchStatus::Missing));
        assert_eq!(state(&ctrl), ImageLaunch::Missing);
        let retry = start_launch(&mut ctrl, GeneratedImageTarget::Files);
        ctrl.handle_event(result(first, GeneratedImageLaunchStatus::Changed));
        assert_eq!(state(&ctrl), ImageLaunch::Opening(retry));
        ctrl.handle_event(result(retry, GeneratedImageLaunchStatus::Opened));
        assert_eq!(state(&ctrl), ImageLaunch::Ready);
        let pending = start_launch(&mut ctrl, GeneratedImageTarget::Files);
        ctrl.handle_event(AgentEvent::Disconnected);
        ctrl.handle_event(result(pending, GeneratedImageLaunchStatus::Opened));
        assert_eq!(state(&ctrl), ImageLaunch::Unavailable);
        refused(ctrl.handle_intent(open("thread", "image-sunset")));
    }
}

#[test]
fn generated_image_launch_sends_only_ids_on_a_separate_connection_while_stop_stays_available() {
    let dir = short_temp_dir("cs-image");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let (tx, mut rx) = events::channel();
    let sender = start(sock, tx.carrying());
    let mut main = accept_status_request(&listener);
    send_bootstrap_status(&mut main);
    assert_eq!(read_frame(&mut main).unwrap()["op"], "list");
    main.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    assert_eq!(read_frame(&mut main).unwrap()["op"], "watch");
    main.write_all(&encode_frame(&json!({"reply":"activity","working":[],"waiting":[]})))
        .unwrap();
    assert_eq!(read_frame(&mut main).unwrap()["op"], "list");
    main.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    answer_waits_and_projects(&mut main);
    run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| {
        matches!(event, AgentEvent::Connected { .. })
    });
    listener.set_nonblocking(true).unwrap();
    for (id, status) in [
        ("other", GeneratedImageLaunchStatus::Unavailable),
        ("image-sunset", GeneratedImageLaunchStatus::Missing),
    ] {
        let started = Instant::now();
        sender.dispatch(AgentCommand::OpenGeneratedImage {
            request: OpenGeneratedImage {
                thread: "thread".into(),
                id: "image-sunset".into(),
                target: GeneratedImageTarget::Viewer,
            },
            started,
        });
        let mut action = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    assert!(started.elapsed() < INIT_DEADLINE);
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
        };
        action.set_read_timeout(Some(INIT_DEADLINE)).unwrap();
        assert_eq!(read_frame(&mut action).unwrap(), json!({"version":1}));
        action.write_all(&encode_frame(&json!({"version":1}))).unwrap();
        assert_eq!(
            read_frame(&mut action).unwrap(),
            json!({"op":"open-generated-image","thread":"thread","id":"image-sunset","target":"viewer"})
        );
        sender.stop_turn("thread".into(), Some(1));
        assert_eq!(
            read_frame(&mut main).unwrap(),
            json!({"op":"stop","thread":"thread","turn":1})
        );
        action
            .write_all(&encode_frame(
                &json!({"reply":"generated-image-launch","thread":"thread","id":id,"status":"missing"}),
            ))
            .unwrap();
        run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| match event {
            AgentEvent::GeneratedImageLaunch {
                thread,
                id,
                started: when,
                status: actual,
            } => {
                assert_eq!(thread, "thread");
                assert_eq!(id, "image-sunset");
                assert_eq!(when, started);
                assert_eq!(actual, status);
                true
            }
            AgentEvent::Error { .. } => panic!("image launch raised a thread error"),
            _ => false,
        });
    }
    drop(listener);
    std::fs::remove_dir_all(dir).unwrap();
}
