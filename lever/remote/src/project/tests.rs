// SPDX-License-Identifier: MIT

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_protocol::remote::Cursor;
use proptest::prelude::*;
use serde_json::{from_value, json};
use wire::{Attachment, DesktopWait, Prompt, Reply, Row, SubagentItem, TextSource};

mod diffs;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGP4DwABAQEAsTj2FAAAAABJRU5ErkJggg==";

#[test]
fn only_the_threads_current_prompts_have_answer_ids() {
    let summary = from_value(json!({"thread":"t1","project":"p","archived":true,"unread":true})).unwrap();
    let status = from_value(json!({
        "roots":["t1"], "shares":["t1"],
        "prompts":{
            "t1":[
                {"request":"a","answers":[{"answer":"once"}]},
                {"request":"q","kind":"question","questions":[{"id":"one","prompt":"Which?"}]},
                {"request":"s","secret":{"reason":"Sign in","fields":[{"name":"otp","label":"Code"}],"expires_at":1,"ttl_seconds":60}},
                {"request":"old","state":"answered","answers":[{"answer":"once"}]},
                {"request":"gone","state":"withdrawn","answers":[{"answer":"once"}]}
            ],
            "t2":[{"request":"foreign","answers":[{"answer":"once"}]}]
        }
    })).unwrap();
    let item = thread(&summary, &status, None);
    assert!(item.archived && item.unread);
    assert_eq!(item.project.as_deref(), Some("p"));
    assert_eq!(item.desktop_waiting, [DesktopWait::RootAsk, DesktopWait::WindowShare]);
    assert!(matches!(&item.pending[..], [
        Prompt::Permission{id: p,answers,..}, Prompt::Questions{id: q,questions}, Prompt::Secret{id: s,fields,..}
    ] if p == "a" && q == "q" && s == "s" && answers[0].label == "Allow once" && questions[0].id == "one" && fields[0].name == "otp"));
    for shares in [vec![], vec!["t1".to_owned()]] {
        let asks = local::RemoteStatus {
            shares,
            desktop: vec!["t1".into()],
            ..Default::default()
        };
        assert_eq!(
            thread(&summary, &asks, None).desktop_waiting,
            [DesktopWait::WindowShare]
        );
    }
    let clear = thread(&summary, &local::RemoteStatus::default(), None);
    assert!(clear.pending.is_empty() && clear.desktop_waiting.is_empty());
}

#[test]
fn a_question_without_fields_keeps_its_offered_answers() {
    let request = from_value(json!({
        "request":"fallback","kind":"question","title":"Question",
        "questions":[],"answers":[{"answer":"no","name":"Skip"}]
    }))
    .unwrap();
    let Some(Prompt::Permission { id, title, answers, .. }) = prompt(&request) else {
        panic!("missing fallback answers")
    };
    assert_eq!(id, "fallback");
    assert_eq!(title, "Question");
    assert_eq!(
        answers,
        [wire::Choice {
            id: "no".into(),
            label: "Skip".into()
        }]
    );
}

#[test]
fn folds_preserve_byte_positions_and_subagent_message_order() {
    let record = from_value(json!({
        "turn":5,"message":"Work","answer":"é!","state":"working",
        "thoughts":[{"thought":"r","text":"Plan","at":0,"order":1}],
        "acts":[{"act":"a","state":"done","at":2,"order":2,"detail":"Output"}],
        "steered":[{"text":"Go","at":2,"order":3}],
        "subagents":[{"subagent":"s","at":3,"order":4,
            "messages":[{"role":"answer","text":"First","order":1},{"role":"answer","text":"Last","order":3}],
            "acts":[{"act":"w","order":2}]}],
        "cut":[{"text":"subagent-message","subagent":"s","index":1,"bytes":90}],
        "queued":[{"queued":"q","text":"Later","state":"confirming"}],
        "changes":{"files":2,"incomplete":false,"with_others":1}
    }))
    .unwrap();
    let item = turn("thread", &record, None);
    let [
        Row::Thought { at: 0, .. },
        Row::Work { at: 2, work },
        Row::Steer { at: 2, .. },
        Row::Subagent { at: 3, items, .. },
    ] = item.rows.as_slice()
    else {
        panic!("wrong timeline")
    };
    assert_eq!(work.preview, "Output");
    assert!(
        matches!(items.as_slice(), [SubagentItem::Message { .. }, SubagentItem::Work { .. }, SubagentItem::Message { text, .. }] if text == "Last")
    );
    assert!(matches!(
        item.cut.as_slice(),
        [TextSource::SubagentMessage { index: 1, .. }]
    ));
    assert_eq!(item.queued[0].state, wire::QueuedState::Confirming);
    assert_eq!(item.changes.unwrap().with_others, 1);
}

#[test]
fn only_a_recorded_attachment_can_trigger_a_read_and_previews_need_no_file_access() {
    let record = from_value(json!({
        "turn":4,"message":"Look",
        "images":[{"id":"img-demo","mime_type":"image/png","width":1,"height":1}],
        "acts":[{"act":"a","generated_image":{"id":"image-demo","mime_type":"image/jpeg","width":10,"height":10,
            "model":"studio","source":{"harness":"demo"},"thumbnail_base64":PNG}}],
        "subagents":[{"subagent":"s","acts":[{"act":"b","viewed_images":[{"id":"viewed-demo","width":1,"height":1,"thumbnail_base64":PNG}]}]}]
    })).unwrap();
    let ids = turn("t", &record, None).images;
    assert_eq!(
        ids,
        ["4:sent:img-demo", "4:generated:image-demo", "4:viewed:viewed-demo"]
    );
    let read = |id: &str| image("t", id, std::slice::from_ref(&record), Cursor::start().unwrap());
    let Image::Fetch(request) = read(&ids[0]) else {
        panic!("expected an attachment read")
    };
    assert_eq!(
        *request,
        local::ClientRequest::ReadAttachment {
            thread: "t".into(),
            id: "img-demo".into()
        }
    );
    for id in &ids[1..] {
        assert!(
            matches!(read(id), Image::Ready(Reply::Image{mime_type,data_base64,..}) if mime_type == "image/png" && data_base64 == PNG)
        );
    }
    for id in [
        "4:sent:../../etc/passwd",
        "5:sent:img-demo",
        "4:sent:image-demo",
        "4:sent:missing",
    ] {
        assert!(matches!(read(id), Image::Ready(Reply::Error { .. })));
    }
}

#[test]
fn sent_files_appear_with_their_message_and_never_name_a_host_path() {
    let image = |id: &str| json!({"id":id,"mime_type":"image/png","width":2,"height":1,"label":"Desk"});
    let document = |name: &str| json!({"id":"doc","name":name,"mime_type":"text/plain","size":7,"path":"/private/doc"});
    let record = from_value(json!({
        "turn":4,"message":"Look","images":[image("img-a"), image("../a")],"documents":[document("a.txt")],
        "steered":[{"text":"And","images":[image("img-b")]}],
        "queued":[{"queued":"q","text":"","state":"queued","documents":[document("b.txt")]}]
    }))
    .unwrap();
    let item = turn("t", &record, None);
    let picture = |image: &str| Attachment::Image {
        image: image.into(),
        name: Some("Desk".into()),
        width: 2,
        height: 1,
    };
    let file = |name: &str| Attachment::Document {
        name: name.into(),
        mime_type: "text/plain".into(),
        bytes: 7,
    };
    assert_eq!(item.attachments, [picture("4:sent:img-a"), file("a.txt")]);
    let [Row::Steer { attachments, .. }] = item.rows.as_slice() else {
        panic!("expected the added message")
    };
    assert_eq!(*attachments, [picture("4:sent:img-b")]);
    assert_eq!(item.queued[0].attachments, [file("b.txt")]);
    assert_eq!(item.images, ["4:sent:img-a", "4:sent:img-b"]);
    assert!(!serde_json::to_string(&item).unwrap().contains("/private"));
}

#[test]
fn an_attachment_reply_must_match_and_fit_the_decoded_byte_limit() {
    let read = |key: &str, data_base64: String| {
        image_reply(
            "1:sent:img-demo",
            local::Reply::Attachment {
                id: key.into(),
                mime_type: "image/png".into(),
                width: 1,
                height: 1,
                data_base64,
            },
            Cursor::start().unwrap(),
        )
    };
    assert!(matches!(read("img-demo", PNG.into()), Reply::Image { .. }));
    assert!(matches!(read("img-other", PNG.into()), Reply::Error { .. }));
    assert!(matches!(read("img-demo", "invalid".into()), Reply::Error { .. }));
    let mut bytes = STANDARD.decode(PNG).unwrap();
    bytes.resize(local::MAX_ATTACHMENT_PNG_BYTES + 1, 0);
    assert!(matches!(read("img-demo", STANDARD.encode(bytes)), Reply::Error { .. }));
}

proptest! {
    #[test]
    fn image_keys_have_a_positive_canonical_turn_and_a_single_plain_id(turn in any::<u64>(), key in ".{0,130}") {
        let expected = (1..i64::MAX as u64).contains(&turn) && (1..=64).contains(&key.len()) &&
            key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        prop_assert_eq!(image_turn(&format!("{turn}:sent:{key}")), expected.then_some(turn));
    }
}
