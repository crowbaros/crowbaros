use super::*;
use crate::attachments::previews::attachments_root;
use crate::attachments::{PictureFile, ViewedPicture};
use crowbar_protocol::lever::ReplyPicture;
use std::fs;
use std::os::unix::fs::symlink;

fn act(store: &Store, turn: u64, call: &str) -> ActPlace {
    store
        .upsert_act(
            &ActPatch {
                thread_id: "thread",
                turn_number: turn,
                harness_call_id: call,
                is_new: true,
                kind: Some("read"),
                title: Some("Read"),
                state: Some(&ActState::Done),
                detail: Some("shot.png"),
                replace_detail: false,
            },
            12,
        )
        .unwrap();
    store.act_of_call("thread", None, call).unwrap().unwrap()
}

fn picture(content: &str) -> ViewedPicture {
    ViewedPicture {
        sha256: content.into(),
        width: 1200,
        height: 600,
        thumbnail: format!("{content} small").into_bytes(),
        copy: format!("{content} large").into_bytes(),
        name: Some("shot.png".into()),
        original: Some(PictureFile {
            path: format!("/example/{content}.png"),
            sha256: "of the file".into(),
            bytes: 9,
        }),
    }
}

#[test]
fn a_repeated_child_call_places_pictures_on_the_latest_run() {
    let store = store_in_temp("viewed-runs");
    let first = begin_thread(&store, "thread", "Check");
    store.finish_turn("thread", first, &TurnState::Done, None, 12).unwrap();
    let second = store.begin_turn("thread", None, "Again", None, 13).unwrap();
    for turn in [first, second] {
        let (_, helper) = store
            .upsert_subagent(
                &SubagentPatch {
                    thread_id: "thread",
                    turn_number: turn,
                    harness_session_id: "review",
                    origin: SubagentOrigin::Launch,
                    title: Some("Read"),
                    state: Some(SubagentState::Done),
                    error: None,
                },
                14,
            )
            .unwrap();
        store
            .upsert_subagent_act(
                &SubagentActPatch {
                    subagent_id: &helper.id,
                    thread_id: "thread",
                    harness_call_id: "view",
                    kind: Some("read"),
                    title: Some("View"),
                    state: Some(&ActState::Done),
                    detail: None,
                    replace_detail: false,
                },
                15,
            )
            .unwrap();
    }
    for reverse in [false, true] {
        store
            .conn
            .pragma_update(None, "reverse_unordered_selects", reverse)
            .unwrap();
        let place = store.act_of_call("thread", Some("review"), "view").unwrap().unwrap();
        assert_eq!(place.turn, second);
    }
}

#[test]
fn pictures_seen_no_more_go_with_their_files_when_an_act_reports_others() {
    let store = store_in_temp("viewed-replaced");
    let turn = begin_thread(&store, "thread", "Look");
    let (first, second) = (act(&store, turn, "first"), act(&store, turn, "second"));
    let ids = |record: &ActRecord| -> Vec<String> { record.viewed_images.iter().map(|v| v.id.clone()).collect() };
    let before = store
        .record_viewed_images("thread", &first, vec![(0, picture("a")), (2, picture("b"))])
        .unwrap();
    store
        .record_viewed_images("thread", &second, vec![(0, picture("b"))])
        .unwrap();
    let after = store
        .record_viewed_images("thread", &first, vec![(0, picture("c"))])
        .unwrap();
    assert_eq!(after.detail.as_deref(), Some("shot.png"));
    let (before, after) = (ids(&before), ids(&after));
    let folder = attachments_root(store.path().parent().unwrap()).join("thread/viewed");
    for (id, kept) in [(&before[0], false), (&before[1], true), (&after[0], true)] {
        for file in [format!("{id}.png"), format!("{id}.full.png")] {
            assert_eq!(folder.join(file).exists(), kept);
        }
        assert_eq!(store.viewed_files("thread", id).unwrap().is_some(), kept);
        assert!(store.viewed_files("other", id).unwrap().is_none());
    }
    store.delete_thread("thread", 14).unwrap();
    let rows: i64 = store
        .conn
        .query_row(
            "SELECT (SELECT count(*) FROM viewed_images) + (SELECT count(*) FROM act_images)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
    let refused = store.record_viewed_images("thread", &first, vec![(0, picture("d"))]);
    assert!(refused.is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 4);
}

#[test]
fn a_threads_record_is_read_without_thumbnails_until_they_are_asked_for() {
    let store = store_in_temp("viewed-lazily");
    let turn = begin_thread(&store, "thread", "Look");
    let place = act(&store, turn, "view");
    let live = store
        .record_viewed_images("thread", &place, vec![(0, picture("a"))])
        .unwrap();
    assert!(!live.viewed_images[0].thumbnail_base64.is_empty());
    let mut record = store.get_thread("thread").unwrap().unwrap();
    let read = &record.turns[0].acts[0].viewed_images;
    assert!(read[0].thumbnail_base64.is_empty());
    assert_eq!(
        (&read[0].id, &read[0].name),
        (&live.viewed_images[0].id, &live.viewed_images[0].name)
    );
    store.fill_viewed_thumbnails("thread", &mut record.turns[0]);
    assert_eq!(record.turns[0].acts[0].viewed_images, live.viewed_images);
}

#[test]
fn a_turn_carries_the_newest_thumbnails_that_fit_its_limit() {
    let store = store_in_temp("viewed-within");
    let turn = begin_thread(&store, "thread", "Look");
    for call in ["one", "two", "three"] {
        let place = act(&store, turn, call);
        store
            .record_viewed_images("thread", &place, vec![(0, picture(call))])
            .unwrap();
    }
    let unread = store.get_thread("thread").unwrap().unwrap().turns.remove(0);
    let mut whole = unread.clone();
    store.fill_viewed_thumbnails("thread", &mut whole);
    let sizes: Vec<_> = whole
        .acts
        .iter()
        .map(|act| act.viewed_images[0].thumbnail_base64.len())
        .collect();
    assert!(sizes.iter().all(|size| *size > 0));
    let total: usize = sizes.iter().sum();
    for limit in 0..=total {
        let mut turn = unread.clone();
        store.fill_thumbnails_within("thread", &mut turn, limit);
        let carried: Vec<_> = turn
            .acts
            .iter()
            .map(|act| act.viewed_images[0].thumbnail_base64.len())
            .collect();
        let without = carried.iter().take_while(|size| **size == 0).count();
        assert_eq!(carried[without..], sizes[without..], "{limit}");
        assert!(carried.iter().sum::<usize>() <= limit);
        assert!(
            without == 0 || sizes[without - 1..].iter().sum::<usize>() > limit,
            "{limit}"
        );
    }
}

#[test]
fn a_linked_folder_is_neither_written_nor_read() {
    let store = store_in_temp("viewed-linked");
    let turn = begin_thread(&store, "thread", "Look");
    let place = act(&store, turn, "view");
    let state = store.path().parent().unwrap().to_path_buf();
    let folder = attachments_root(&state).join("thread/viewed");
    let elsewhere = state.join("elsewhere");
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, &folder).unwrap();
    assert!(
        store
            .record_viewed_images("thread", &place, vec![(0, picture("a"))])
            .is_err()
    );
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    let record = store.get_thread("thread").unwrap().unwrap();
    assert!(record.turns[0].acts[0].viewed_images.is_empty());
}

fn reply_picture(store: &Store, turn: u64) -> String {
    let speaker = Speaker {
        thread: "thread".into(),
        turn,
        subagent: None,
    };
    store.append_answer("thread", turn, "![Shot](shot.png)", 13).unwrap();
    store.finish_turn("thread", turn, &TurnState::Done, None, 14).unwrap();
    let said = store.said(&speaker, 0).unwrap().unwrap();
    let embed = NewVideo {
        message: None,
        at: 0,
        name: "shot.png".into(),
        path: "/example/shot.png".into(),
    };
    let (placed, _) = store.add_videos(&speaker, said.turn_id, vec![embed]).unwrap().remove(0);
    assert_eq!(placed.video.picture, Some(ReplyPicture::Pending));
    assert_eq!(store.video_source("thread", &placed.video.id).unwrap(), None);
    placed.video.id
}

#[test]
fn a_reply_picture_stays_pending_on_resume_only_while_its_job_can_finish() {
    let store = store_in_temp("reply-picture-pending");
    let turn = begin_thread(&store, "thread", "Look");
    reply_picture(&store, turn);
    let resumed = |store: &Store| {
        let record = store.get_thread_turns("thread", turn, turn).unwrap().unwrap();
        record.turns[0].videos[0].picture.clone()
    };
    assert_eq!(resumed(&store), Some(ReplyPicture::Pending));
    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 15).unwrap();
    assert_eq!(resumed(&reopened), Some(ReplyPicture::Unavailable));
}

#[test]
fn a_tool_can_return_different_bytes_for_the_file_embedded_in_a_reply() {
    let store = store_in_temp("reencoded-picture");
    let turn = begin_thread(&store, "thread", "Look");
    let place = act(&store, turn, "first");
    let read = store
        .record_viewed_images("thread", &place, vec![(0, picture("reencoded"))])
        .unwrap();
    let id = reply_picture(&store, turn);
    let shown = store
        .record_reply_picture("thread", &id, Some(picture("file")))
        .unwrap()
        .unwrap();
    let Some(ReplyPicture::Kept(image)) = shown.video.picture else {
        panic!()
    };
    let tool = &read.viewed_images[0];
    assert_ne!(image.id, tool.id);
    assert!(image.original_id.is_some());
    assert_eq!(image.original_id, tool.original_id);
    let resumed = store.get_thread("thread").unwrap().unwrap();
    let saved = &resumed.turns[0];
    let Some(ReplyPicture::Kept(kept)) = &saved.videos[0].picture else {
        panic!()
    };
    assert_eq!(kept.original_id, image.original_id);
    assert_eq!(saved.acts[0].viewed_images[0].original_id, image.original_id);
}

#[test]
fn the_reply_keeps_its_copy_when_an_act_replaces_the_same_picture_and_others_fill_the_budget() {
    let store = store_in_temp("reply-picture");
    let turn = begin_thread(&store, "thread", "Look");
    let place = act(&store, turn, "first");
    let second = act(&store, turn, "second");
    let first = store
        .record_viewed_images("thread", &place, vec![(0, picture("a"))])
        .unwrap();
    let id = reply_picture(&store, turn);
    let shown = store
        .record_reply_picture("thread", &id, Some(picture("a")))
        .unwrap()
        .unwrap();
    let image = &first.viewed_images[0];
    assert_eq!(shown.video.picture, Some(ReplyPicture::Kept(image.clone())));
    assert_eq!(store.video_source("thread", &id).unwrap(), None);
    let other = store
        .record_viewed_images("thread", &place, vec![(0, picture("b"))])
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE viewed_images SET copy_bytes=64*1024*1024 WHERE id=?1",
            [&other.viewed_images[0].id],
        )
        .unwrap();
    store
        .record_viewed_images("thread", &second, vec![(0, picture("c"))])
        .unwrap();
    assert!(
        store
            .viewed_files("thread", &other.viewed_images[0].id)
            .unwrap()
            .unwrap()
            .copy_sha256
            .is_none()
    );
    let files = store.viewed_files("thread", &image.id).unwrap().unwrap();
    assert_eq!(files.originals, [picture("a").original.unwrap()]);
    assert!(files.copy_sha256.is_some());
    assert!(store.viewed_files("other", &image.id).unwrap().is_none());
    let mut record = store.get_thread("thread").unwrap().unwrap();
    store.fill_video_stills("thread", &mut record.turns[0]);
    assert_eq!(record.turns[0].videos, [shown.video]);
    store.delete_thread("thread", 15).unwrap();
    assert!(store.viewed_files("thread", &image.id).unwrap().is_none());
    assert!(
        store
            .record_reply_picture("thread", &id, Some(picture("x")))
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_unsaved_reply_picture_reports_the_failure_live_and_on_replay_and_leaves_no_files() {
    let store = store_in_temp("reply-picture-unsaved");
    let turn = begin_thread(&store, "thread", "Look");
    let id = reply_picture(&store, turn);
    store
        .conn
        .execute_batch("CREATE TEMP TRIGGER full BEFORE UPDATE ON main.videos BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let shown = store
        .record_reply_picture("thread", &id, Some(picture("a")))
        .unwrap()
        .unwrap();
    assert_eq!(shown.video.picture, Some(ReplyPicture::Unavailable));
    let record = store.get_thread("thread").unwrap().unwrap();
    assert_eq!(record.turns[0].videos, [shown.video]);
    let folder = attachments_root(store.path().parent().unwrap()).join("thread/viewed");
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
}
