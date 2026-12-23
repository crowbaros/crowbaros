use super::*;
use crate::attachments::previews::attachments_root;
use crate::attachments::{StillPicture, VideoFile};
use crowbar_protocol::lever::ForkThread;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

fn speaker(turn: u64) -> Speaker {
    Speaker {
        thread: "thread".into(),
        turn,
        subagent: None,
    }
}

fn embedded(store: &Store, turn: u64, at: u64) -> Option<PlacedVideo> {
    let said = store.said(&speaker(turn), 0).unwrap().unwrap();
    let video = NewVideo {
        message: None,
        at,
        name: "demo.mp4".into(),
        path: "/example/demo.mp4".into(),
    };
    let mut added = store.add_videos(&speaker(turn), said.turn_id, vec![video]).unwrap();
    added.pop().map(|(placed, path)| {
        assert_eq!(path, "/example/demo.mp4");
        placed
    })
}

fn still() -> StillPicture {
    StillPicture {
        width: 64,
        height: 36,
        png: b"a still".to_vec(),
    }
}

fn answered(name: &str) -> (Store, u64) {
    let store = store_in_temp(name);
    let turn = begin_thread(&store, "thread", "Record it");
    store
        .append_answer("thread", turn, "![Demo](/example/demo.mp4)", 11)
        .unwrap();
    store.finish_turn("thread", turn, &TurnState::Done, None, 12).unwrap();
    (store, turn)
}

#[test]
fn a_place_in_a_reply_holds_one_video_whose_still_is_read_only_when_asked_for() {
    let (store, turn) = answered("video-row");
    let placed = embedded(&store, turn, 0).unwrap();
    assert_eq!(embedded(&store, turn, 0), None);
    let id = &placed.video.id;
    let shown = store.record_video_still("thread", id, &still()).unwrap().unwrap();
    let mut record = store.get_thread("thread").unwrap().unwrap();
    assert_eq!(record.turns[0].videos, std::slice::from_ref(&placed.video));
    store.fill_video_stills("thread", &mut record.turns[0]);
    assert_eq!(record.turns[0].videos, [shown.video]);

    assert_eq!(
        store.video_source("thread", id).unwrap(),
        Some(VideoSource::Named(PathBuf::from("/example/demo.mp4")))
    );
    let file = VideoFile {
        path: "/real/demo.mp4".into(),
        identity: "1:2:3".into(),
    };
    store.set_video_file("thread", id, &file).unwrap();
    assert_eq!(
        store.video_source("thread", id).unwrap(),
        Some(VideoSource::Found(file))
    );
    assert_eq!(store.video_source("other", id).unwrap(), None);
    assert_eq!(store.record_video_still("other", id, &still()).unwrap(), None);
}

#[test]
fn a_still_that_cannot_be_recorded_leaves_no_file() {
    let (store, turn) = answered("video-unsaved");
    let id = embedded(&store, turn, 0).unwrap().video.id;
    let folder = attachments_root(store.path().parent().unwrap()).join("thread/videos");
    store
        .conn
        .execute_batch("CREATE TEMP TRIGGER full BEFORE UPDATE ON main.videos BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    assert!(store.record_video_still("thread", &id, &still()).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    store.conn.execute_batch("DROP TRIGGER full").unwrap();

    let elsewhere = folder.with_file_name("elsewhere");
    fs::rename(&folder, &elsewhere).unwrap();
    symlink(&elsewhere, &folder).unwrap();
    assert!(store.record_video_still("thread", &id, &still()).is_err());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn a_fork_has_the_words_and_none_of_the_videos_and_a_deleted_thread_leaves_no_row() {
    let (store, turn) = answered("video-fork");
    let id = embedded(&store, turn, 0).unwrap().video.id;
    let request = ForkThread {
        thread: "thread".into(),
        key: "a".repeat(32),
        point: None,
        before: false,
    };
    let (fork, _) = store.fork_thread(&request, 13).unwrap();
    let copied = store.get_thread(&fork).unwrap().unwrap();
    assert!(copied.turns[0].answer.contains("![Demo]"));
    assert!(copied.turns[0].videos.is_empty());
    store.delete_thread("thread", 14).unwrap();
    assert_eq!(store.record_video_still("thread", &id, &still()).unwrap(), None);
    assert!(!attachments_root(store.path().parent().unwrap()).join("thread").exists());
    let rows: i64 = store
        .conn
        .query_row("SELECT count(*) FROM videos", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn threads_from_before_embedded_videos_are_unchanged() {
    let (store, turn) = answered("before-videos");
    let path = store.path().to_path_buf();
    let before = store.get_thread("thread").unwrap().unwrap();
    store
        .conn
        .execute_batch("DROP TABLE videos; UPDATE meta SET value='54' WHERE key='schema_version';")
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    let after = store.get_thread("thread").unwrap().unwrap();
    assert_eq!(format!("{:?}", after.turns), format!("{:?}", before.turns));
    assert!(embedded(&store, turn, 0).is_some());
}

#[test]
fn an_answer_is_settled_up_to_the_last_thing_that_came_after_it() {
    let store = store_in_temp("video-settled");
    let turn = begin_thread(&store, "thread", "Record it");
    let settled = |already| {
        let said = store.said(&speaker(turn), already).unwrap().unwrap();
        (said.settled, said.whole, said.passages.len(), said.stopped)
    };
    store.append_answer("thread", turn, "Ünfinished", 11).unwrap();
    assert_eq!(settled(0), (0, false, 0, false));
    store.append_thought("thread", turn, None, "Hm", 12).unwrap();
    assert_eq!(settled(0), (11, true, 1, false));
    assert_eq!(store.append_answer("thread", turn, " words", 13).unwrap(), "\n\n");
    assert_eq!(settled(0), (11, false, 1, false));
    assert_eq!(settled(11), (11, false, 0, false));
    store
        .finish_turn("thread", turn, &TurnState::Stopped, None, 14)
        .unwrap();
    assert_eq!(settled(11), (19, true, 1, true));
    assert_eq!(store.said(&speaker(turn + 1), 0).unwrap(), None);
}
