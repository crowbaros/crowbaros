use super::*;
use crate::agent::types::pictures_of_run;
use crate::agent::{AgentIntent, ThreadAction, connected_controller};
use crowbar_protocol::lever::{
    GeneratedImageLaunchStatus, ViewedImageCopy, ViewedImageReply, ViewedImageRequest, ViewedImageWire,
};
use proptest::prelude::*;
use serde_json::{Value, json};

fn look(id: &str, picture: &str) -> Value {
    json!({
        "act":id, "kind":"read", "title":"captures/one.png", "state":"done",
        "viewed_images":[{"id":picture,"name":"one.png","width":640,"height":480,"thumbnail_base64":"cG5n"}]
    })
}

#[test]
fn pictures_come_with_the_act_live_and_on_resume_and_stay_in_the_run() {
    let mut event = look("act-1", "viewed-1");
    event["event"] = json!("act");
    event["thread"] = json!("thread");
    event["turn"] = json!(1);
    let Some(AgentEvent::Act { act, .. }) = parse_agent_event(&event) else {
        panic!("missing act")
    };
    let resumed = parse_turn(&json!({"turn":1,"message":"Look","acts":[look("act-1", "viewed-1")]})).unwrap();
    assert_eq!(act, resumed.acts[0]);
    assert_eq!(act.viewed_images[0].id, "viewed-1");
    assert!(!serde_json::to_string(&act).unwrap().contains("cG5n"));
    for (key, value) in [("state", "working"), ("state", "failed"), ("kind", "generate_image")] {
        let mut other = event.clone();
        other[key] = json!(value);
        assert!(
            matches!(parse_agent_event(&other), Some(AgentEvent::Act { act, .. }) if act.viewed_images.is_empty()),
            "{key} {value}"
        );
    }
    let turn = parse_turn(&json!({
        "turn":1, "state":"working", "message":"Look", "answer":"Done.",
        "acts":[{"act":"before","state":"done","at":0},look("act-1", "viewed-1"),{"act":"after","state":"done","at":0}]
    }))
    .unwrap();
    assert_eq!(
        turn.timeline()
            .iter()
            .filter(|item| matches!(item, TimelineItem::WorkBurst { .. }))
            .count(),
        1
    );
}

#[test]
fn pictures_that_come_after_the_turn_ended_reach_their_act_and_only_its_owner() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("thread".into())));
    let seen = |id: &str| json!({"act":id,"kind":"read","title":"one.png","state":"done","detail":"640 × 480"});
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"thread","turns":[{
            "turn":1,"message":"Look","state":"done","acts":[seen("act-1")],
            "subagents":[{"subagent":"helper","title":"Helper","state":"done","acts":[seen("act-1")]}]
        }]}))
        .unwrap(),
    );
    let counts = |ctrl: &crate::agent::AgentController| {
        let turn = &ctrl.state().turns()[0];
        [&turn.acts, &turn.subagents[0].acts].map(|acts| pictures_of_run(acts).len())
    };
    assert_eq!(counts(&ctrl), [0, 0]);
    let mut late = look("act-1", "viewed-1");
    late["thread"] = json!("thread");
    late["turn"] = json!(1);
    late["event"] = json!("subagent-act");
    late["subagent"] = json!("helper");
    ctrl.handle_event(parse_agent_event(&late).unwrap());
    assert_eq!(counts(&ctrl), [0, 1]);
    late["event"] = json!("act");
    late.as_object_mut().unwrap().remove("subagent");
    ctrl.handle_event(parse_agent_event(&late).unwrap());
    assert_eq!(counts(&ctrl), [1, 1]);
}

proptest! {
    #[test]
    fn a_run_shows_each_picture_once_where_it_was_first_seen(
        acts in prop::collection::vec(prop::collection::vec(0u8..12, 0..5), 0..8),
    ) {
        let image = |id: u8| std::sync::Arc::new(ViewedImageWire {
            id: format!("viewed-{id}"), name: None, width: 1, height: 1, thumbnail_base64: String::new(),
        });
        let made: Vec<Act> = acts.iter().enumerate().map(|(at, ids)| {
            let mut act = super::generated_image::completed_act();
            act.generated_image = None;
            act.id = format!("act-{at}");
            act.viewed_images = ids.iter().copied().map(image).collect();
            act
        }).collect();
        let seen: Vec<(usize, u8)> = acts.iter().enumerate()
            .flat_map(|(at, ids)| ids.iter().map(move |id| (at, *id))).collect();
        let expected: Vec<(String, String)> = seen.iter().enumerate()
            .filter(|(place, (_, id))| !seen[..*place].iter().any(|(_, before)| before == id))
            .map(|(_, (at, id))| (format!("act-{at}"), format!("viewed-{id}"))).collect();
        let shown: Vec<(String, String)> = pictures_of_run(&made).into_iter()
            .map(|picture| (picture.act.to_owned(), picture.image.id.clone())).collect();
        prop_assert_eq!(shown, expected);
    }
}

pub(super) struct Lever {
    listener: UnixListener,
    main: UnixStream,
    pub(super) sender: super::super::CommandSender,
    pub(super) rx: events::Receiver,
    pub(super) tx: events::Sender,
    pub(super) dir: PathBuf,
}

pub(super) fn connected_lever(prefix: &str) -> Lever {
    let dir = short_temp_dir(prefix);
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let (tx, mut rx) = events::channel();
    let sender = start(sock, tx.carrying());
    let mut main = accept_status_request(&listener);
    send_bootstrap_status(&mut main);
    for (op, reply) in [
        ("list", json!({"reply":"list","threads":[]})),
        ("watch", json!({"reply":"activity","working":[],"waiting":[]})),
        ("list", json!({"reply":"list","threads":[]})),
    ] {
        assert_eq!(read_frame(&mut main).unwrap()["op"], op);
        main.write_all(&encode_frame(&reply)).unwrap();
    }
    answer_waits_and_projects(&mut main);
    run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| {
        matches!(event, AgentEvent::Connected { .. })
    });
    Lever {
        listener,
        main,
        sender,
        rx,
        tx,
        dir,
    }
}

impl Lever {
    pub(super) fn accept(&self) -> UnixStream {
        let (mut peer, _) = self.listener.accept().unwrap();
        peer.set_read_timeout(Some(INIT_DEADLINE)).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), json!({"version":1}));
        peer.write_all(&encode_frame(&json!({"version":1}))).unwrap();
        peer
    }

    fn viewed(&mut self) -> ViewedImageReply {
        let mut found = None;
        run_with_deadline(&mut self.rx, &self.tx, INIT_DEADLINE, |event| match event {
            AgentEvent::ViewedImage(reply) => {
                found = Some(reply);
                true
            }
            AgentEvent::Error { .. } => panic!("reading a picture raised a thread error"),
            _ => false,
        });
        found.unwrap()
    }

    fn read(&self, id: &str) {
        self.sender.dispatch(AgentCommand::ReadViewedImage(request(id)));
    }
}

fn request(id: &str) -> ViewedImageRequest {
    ViewedImageRequest {
        thread: "thread".into(),
        id: id.into(),
    }
}

#[test]
fn a_picture_is_read_apart_from_the_thread_and_every_answer_ends_the_wait() {
    let mut lever = connected_lever("cs-viewed");
    let asked = |id: &str| json!({"op":"read-viewed-image","thread":"thread","id":id});
    let answers = [
        (
            json!({"reply":"viewed-image","thread":"thread","id":"viewed-1","original":true,
                "copy":{"state":"kept","width":2,"height":1,"data_base64":"cG5n"}}),
            ViewedImageCopy::Kept {
                width: 2,
                height: 1,
                data_base64: "cG5n".into(),
            },
            true,
        ),
        (
            json!({"reply":"viewed-image","thread":"thread","id":"viewed-1","original":false,"copy":{"state":"removed"}}),
            ViewedImageCopy::Removed,
            false,
        ),
        (
            json!({"reply":"viewed-image","thread":"thread","id":"another","original":true,"copy":{"state":"removed"}}),
            ViewedImageCopy::Unavailable,
            false,
        ),
        (
            json!({"reply":"error","code":"invalid-request","message":"Unknown op"}),
            ViewedImageCopy::Unavailable,
            false,
        ),
    ];
    for (answer, copy, original) in answers {
        lever.read("viewed-1");
        let mut peer = lever.accept();
        assert_eq!(read_frame(&mut peer).unwrap(), asked("viewed-1"));
        lever.sender.stop_turn("thread".into(), Some(1));
        assert_eq!(
            read_frame(&mut lever.main).unwrap(),
            json!({"op":"stop","thread":"thread","turn":1})
        );
        peer.write_all(&encode_frame(&answer)).unwrap();
        let reply = lever.viewed();
        assert_eq!((reply.thread.as_str(), reply.id.as_str()), ("thread", "viewed-1"));
        assert_eq!((reply.copy, reply.original), (copy, original), "{answer}");
    }
    lever.read("viewed-1");
    drop(lever.accept());
    assert_eq!(lever.viewed().copy, ViewedImageCopy::Unavailable);
    std::fs::remove_dir_all(&lever.dir).unwrap();
}

#[test]
fn a_newer_picture_ends_the_read_before_it_which_says_nothing() {
    let mut lever = connected_lever("cs-newest");
    lever.read("viewed-1");
    let mut first = lever.accept();
    assert_eq!(read_frame(&mut first).unwrap()["id"], "viewed-1");
    for id in ["viewed-2", "viewed-3"] {
        lever.read(id);
    }
    assert_eq!(first.read(&mut [0]).unwrap(), 0);
    let mut replaced = Vec::new();
    let mut newest = loop {
        let (mut peer, _) = lever.listener.accept().unwrap();
        peer.set_read_timeout(Some(INIT_DEADLINE)).unwrap();
        let asked = read_frame(&mut peer).is_ok()
            && peer.write_all(&encode_frame(&json!({"version":1}))).is_ok()
            && read_frame(&mut peer).is_ok_and(|asked| asked["id"] == "viewed-3");
        if asked {
            break peer;
        }
        replaced.push(peer);
    };
    newest
        .write_all(&encode_frame(
            &json!({"reply":"viewed-image","thread":"thread","id":"viewed-3","original":false,"copy":{"state":"removed"}}),
        ))
        .unwrap();
    assert_eq!(lever.viewed().id, "viewed-3");
    std::fs::remove_dir_all(&lever.dir).unwrap();
}

#[test]
fn a_lever_that_takes_no_connection_does_not_hold_up_the_reads() {
    let dir = short_temp_dir("cs-full");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    rustix::net::listen(&listener, 0).unwrap();
    let mut waiting = Vec::new();
    while let Ok(stream) = crowbar_ipc::frames::FramedStream::connect_before(
        &sock,
        4096,
        std::time::Instant::now() + Duration::from_millis(50),
    ) {
        waiting.push(stream);
    }
    let (tx, mut rx) = events::channel();
    let read = super::super::transport::viewed_reads(sock, tx.carrying(), Duration::from_millis(80));
    read(request("viewed-1"));
    run_with_deadline(
        &mut rx,
        &tx,
        INIT_DEADLINE,
        |event| matches!(event, AgentEvent::ViewedImage(reply) if reply.copy == ViewedImageCopy::Unavailable),
    );
    assert!(!waiting.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_picture_that_never_comes_ends_at_the_deadline() {
    let dir = short_temp_dir("cs-late");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let (tx, mut rx) = events::channel();
    let read = super::super::transport::viewed_reads(sock, tx.carrying(), Duration::from_millis(80));
    read(request("viewed-1"));
    let (_silent, _) = listener.accept().unwrap();
    let mut events = 0;
    run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| {
        events += 1;
        matches!(event, AgentEvent::ViewedImage(reply)
            if reply.id == "viewed-1" && reply.copy == ViewedImageCopy::Unavailable && !reply.original)
    });
    assert_eq!(events, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn opening_the_original_sends_only_ids_and_reports_the_attempt() {
    let mut lever = connected_lever("cs-original");
    for (id, status) in [
        ("viewed-1", GeneratedImageLaunchStatus::Changed),
        ("another", GeneratedImageLaunchStatus::Unavailable),
    ] {
        let started = Instant::now();
        lever.sender.dispatch(AgentCommand::OpenViewedImage {
            request: request("viewed-1"),
            started,
        });
        let mut peer = lever.accept();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"open-viewed-image","thread":"thread","id":"viewed-1"})
        );
        peer.write_all(&encode_frame(
            &json!({"reply":"viewed-image-launch","thread":"thread","id":id,"status":"changed"}),
        ))
        .unwrap();
        run_with_deadline(&mut lever.rx, &lever.tx, INIT_DEADLINE, |event| match event {
            AgentEvent::ViewedImageLaunch {
                id,
                started: when,
                status: actual,
                ..
            } => {
                assert_eq!((id.as_str(), when, actual), ("viewed-1", started, status));
                true
            }
            AgentEvent::Error { .. } => panic!("opening the original raised a thread error"),
            _ => false,
        });
    }
    std::fs::remove_dir_all(&lever.dir).unwrap();
}
