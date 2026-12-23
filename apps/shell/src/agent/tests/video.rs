use super::viewed_image::connected_lever;
use super::*;
use crate::agent::{AgentController, AgentEffect, AgentIntent, ThreadAction, connected_controller, types::ReplyVideos};
use crowbar_protocol::lever::{GeneratedImageLaunchStatus, VideoRequest};
use proptest::prelude::*;
use serde_json::{Value, json};

const REPLY: &str = "Here it is.\n\n![Demo](/a/demo.webm)";

fn video(id: &str, at: usize, still: bool) -> Value {
    let mut video = json!({"id":id,"at":at,"name":"demo.webm"});
    if still {
        video["still"] = json!({"width":640,"height":360,"png_base64":"cG5n"});
    }
    video
}

fn event(place: &Value, video: &Value) -> AgentEvent {
    let mut event = json!({"event":"video","thread":"thread","turn":1,"video":video});
    event
        .as_object_mut()
        .unwrap()
        .extend(place.as_object().unwrap().clone());
    parse_agent_event(&event).unwrap()
}

/// The names and places of the videos in a turn's or a subagent's parts.
fn shown(videos: &ReplyVideos<'_>, texts: &[&str]) -> Vec<(String, bool, String)> {
    texts
        .iter()
        .flat_map(|text| {
            videos.within(text).into_iter().map(|placed| {
                (
                    placed.card.video.id.clone(),
                    placed.card.video.still.is_some(),
                    text[placed.range].to_owned(),
                )
            })
        })
        .collect()
}

fn prose(turn: &Turn) -> Vec<&str> {
    turn.timeline()
        .into_iter()
        .filter_map(|item| match item {
            TimelineItem::Prose(text) => Some(text),
            _ => None,
        })
        .collect()
}

fn said(sub: &Subagent) -> Vec<&str> {
    let parts = sub.parts();
    let work = parts.work.into_iter().filter_map(|part| match part {
        WorkPart::Said(text) => Some(text),
        _ => None,
    });
    let answer = parts.answer.into_iter().filter_map(|part| match part {
        AnswerPart::Text(text) => Some(text),
        AnswerPart::Steered(_) => None,
    });
    work.chain(answer).collect()
}

fn opened(turns: &Value) -> AgentController {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("thread".into())));
    ctrl.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"thread","turns":turns})).unwrap());
    ctrl
}

fn turn_with_a_helper(own: &[Value], helpers: &[Value]) -> Value {
    json!([{"turn":1,"state":"done","message":"Record it","answer":REPLY,"videos":own,
        "subagents":[{"subagent":"helper","title":"Helper","state":"done","messages":[
            {"role":"prompt","text":REPLY},{"role":"answer","text":REPLY,"videos":helpers},{"role":"note","text":REPLY}]}]}])
}

#[test]
fn a_video_shows_at_its_embed_live_as_on_resume_and_its_still_is_not_copied_with_the_state() {
    let mut live = opened(&turn_with_a_helper(&[], &[]));
    let check = |ctrl: &AgentController, expected: &[(&str, bool)]| {
        let turn = &ctrl.state().turns()[0];
        let expected: Vec<_> = expected
            .iter()
            .map(|(id, still)| ((*id).to_owned(), *still, "![Demo](/a/demo.webm)".to_owned()))
            .collect();
        let sub = &turn.subagents[0];
        let mut all = shown(&turn.reply_videos(), &prose(turn));
        all.extend(shown(&sub.reply_videos(), &said(sub)));
        assert_eq!(all, expected);
        assert!(!serde_json::to_string(turn).unwrap().contains("cG5n"));
    };
    check(&live, &[]);
    let own = json!({});
    let helper = json!({"subagent":"helper","index":1});
    live.handle_event(event(&own, &video("video-1", 13, false)));
    check(&live, &[("video-1", false)]);
    live.handle_event(event(&helper, &video("video-2", 13, false)));
    check(&live, &[("video-1", false), ("video-2", false)]);
    live.handle_event(event(&own, &video("video-1", 13, true)));
    live.handle_event(event(&helper, &video("video-2", 13, true)));
    let both = [("video-1", true), ("video-2", true)];
    check(&live, &both);
    let resumed = opened(&turn_with_a_helper(
        &[video("video-1", 13, true)],
        &[video("video-2", 13, true)],
    ));
    check(&resumed, &both);
    let videos = |ctrl: &AgentController| {
        let turn = &ctrl.state().turns()[0];
        (turn.videos.clone(), turn.subagents[0].videos.clone())
    };
    assert_eq!(videos(&live), videos(&resumed));

    let mut other = json!({"event":"video","thread":"other","turn":1,"video":video("video-3", 13, false)});
    live.handle_event(parse_agent_event(&other).unwrap());
    other["thread"] = json!("thread");
    other["turn"] = json!(7);
    live.handle_event(parse_agent_event(&other).unwrap());
    live.handle_event(event(
        &json!({"subagent":"nobody","index":0}),
        &video("video-3", 13, false),
    ));
    check(&live, &both);
    other["subagent"] = json!("helper");
    assert!(
        parse_agent_event(&other).is_none(),
        "a subagent's video names its message"
    );
}

#[test]
fn an_embed_shows_as_a_video_only_whole_and_only_where_lever_has_one() {
    let at = |answer: &str, at: usize| {
        let turn =
            parse_turn(&json!({"turn":1,"message":"Record","answer":answer,"videos":[video("video-1", at, true)]}))
                .unwrap();
        shown(&turn.reply_videos(), &prose(&turn)).len()
    };
    assert_eq!(at(REPLY, 13), 1);
    assert_eq!(at(REPLY, 12), 0);
    assert_eq!(at(REPLY, 400), 0);
    assert_eq!(at("Here it is.\n\n![Demo](/a/demo.we", 13), 0);
    assert_eq!(at("Here it is.\n\n[Demo](/a/demo.webm)", 13), 0);
    let cut = parse_turn(
        &json!({"turn":1,"message":"Record","answer":REPLY,"videos":[video("video-1", 13, true)],
        "cut":[{"text":"answer","bytes":90_000}]}),
    )
    .unwrap();
    assert!(shown(&cut.reply_videos(), &prose(&cut)).is_empty(), "{:?}", cut.answer);
}

proptest! {
    #[test]
    fn a_video_shows_in_the_part_that_holds_its_embed_whole(
        pieces in prop::collection::vec(
            prop::sample::select(vec!["![a](/v.mp4)\n", "![b](</a b.webm>)\n", "words\n", "\n", "é", "```\n", "- one\n"]),
            0..12,
        ),
        kept in prop::collection::vec(any::<bool>(), 12),
        acts in prop::collection::vec(0usize..160, 0..4),
    ) {
        let answer = pieces.concat();
        let embeds = crowbar_protocol::video_embed::video_embeds(&answer);
        let rows: Vec<_> = embeds.iter().zip(&kept).filter(|(_, kept)| **kept).map(|(embed, _)| embed.range.clone()).collect();
        let mut acts: Vec<usize> = acts.into_iter().map(|at| answer.floor_char_boundary(at.min(answer.len()))).collect();
        acts.sort_unstable();
        let turn = parse_turn(&json!({
            "turn":1, "message":"Record", "answer":answer, "state":"done",
            "videos":rows.iter().map(|range| video(&format!("video-{}", range.start), range.start, false)).collect::<Vec<_>>(),
            "acts":acts.iter().enumerate()
                .map(|(index, at)| json!({"act":format!("act-{index}"),"kind":"command","title":"ls","state":"done","at":at}))
                .collect::<Vec<_>>(),
        })).unwrap();
        let parts = prose(&turn);
        let expected: Vec<_> = rows.iter()
            .filter(|range| parts.iter().any(|part| {
                let part = turn.answer.substr_range(part).unwrap();
                part.start <= range.start && range.end <= part.end
            }))
            .map(|range| (format!("video-{}", range.start), false, answer[range.clone()].to_owned()))
            .collect();
        prop_assert_eq!(shown(&turn.reply_videos(), &parts), expected);
    }
}

#[test]
fn opening_feedback_follows_the_current_attempt_and_outlasts_a_still_that_comes_late() {
    let open = |thread: &str, id: &str| {
        AgentIntent::Action(ThreadAction::OpenVideo(VideoRequest {
            thread: thread.into(),
            id: id.into(),
        }))
    };
    let started = |effects: Vec<AgentEffect>, id: &str| {
        effects.into_iter().find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::OpenVideo { request, started }) => {
                assert_eq!((request.thread.as_str(), request.id.as_str()), ("thread", id));
                Some(started)
            }
            _ => None,
        })
    };
    for (id, place) in [
        ("video-1", json!({})),
        ("video-2", json!({"subagent":"helper","index":1})),
    ] {
        let mut ctrl = opened(&turn_with_a_helper(
            &[video("video-1", 13, false)],
            &[video("video-2", 13, false)],
        ));
        let launch = |ctrl: &AgentController| {
            let turn = &ctrl.state().turns()[0];
            match id {
                "video-1" => turn.videos[0].launch,
                _ => turn.subagents[0].videos[0].card.launch,
            }
        };
        let result = |started, status| AgentEvent::VideoLaunch {
            thread: "thread".into(),
            id: id.into(),
            started,
            status,
        };
        assert!(started(ctrl.handle_intent(open("other", id)), id).is_none());
        assert!(started(ctrl.handle_intent(open("thread", "video-9")), id).is_none());
        let first = started(ctrl.handle_intent(open("thread", id)), id).unwrap();
        assert!(started(ctrl.handle_intent(open("thread", id)), id).is_none());
        ctrl.handle_event(event(&place, &video(id, 13, true)));
        assert_eq!(launch(&ctrl), ImageLaunch::Opening(first));
        ctrl.handle_event(result(first, GeneratedImageLaunchStatus::Changed));
        assert_eq!(launch(&ctrl), ImageLaunch::Changed);
        let second = started(ctrl.handle_intent(open("thread", id)), id).unwrap();
        ctrl.handle_event(result(first, GeneratedImageLaunchStatus::Missing));
        assert_eq!(launch(&ctrl), ImageLaunch::Opening(second));
        ctrl.handle_event(result(second, GeneratedImageLaunchStatus::Opened));
        assert_eq!(launch(&ctrl), ImageLaunch::Ready);
        started(ctrl.handle_intent(open("thread", id)), id).unwrap();
        ctrl.handle_event(AgentEvent::Disconnected);
        assert_eq!(launch(&ctrl), ImageLaunch::Unavailable);
        assert!(started(ctrl.handle_intent(open("thread", id)), id).is_none());
    }
}

#[test]
fn opening_a_video_sends_only_ids_on_a_connection_of_its_own() {
    let mut lever = connected_lever("cs-video");
    for (id, status) in [
        ("video-1", GeneratedImageLaunchStatus::Missing),
        ("another", GeneratedImageLaunchStatus::Unavailable),
    ] {
        let started = Instant::now();
        lever.sender.dispatch(AgentCommand::OpenVideo {
            request: VideoRequest {
                thread: "thread".into(),
                id: "video-1".into(),
            },
            started,
        });
        let mut peer = lever.accept();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"open-video","thread":"thread","id":"video-1"})
        );
        peer.write_all(&encode_frame(
            &json!({"reply":"video-launch","thread":"thread","id":id,"status":"missing"}),
        ))
        .unwrap();
        run_with_deadline(&mut lever.rx, &lever.tx, INIT_DEADLINE, |event| match event {
            AgentEvent::VideoLaunch {
                thread,
                id,
                started: when,
                status: actual,
            } => {
                assert_eq!((thread.as_str(), id.as_str()), ("thread", "video-1"));
                assert_eq!((when, actual), (started, status));
                true
            }
            AgentEvent::Error { .. } => panic!("opening a video raised a thread error"),
            _ => false,
        });
    }
    std::fs::remove_dir_all(&lever.dir).unwrap();
}
