use super::sides::{MOVED_FROM, check_copy_and_actions, check_moved_from, open_side, project, save_copy_and_actions};
use super::*;
use crowbar_protocol::lever::{ForkThread, ProjectIcon};

fn request(key: char) -> ForkThread {
    ForkThread {
        thread: "parent".into(),
        key: key.to_string().repeat(32),
        point: None,
        before: false,
    }
}

fn icons(store: &Store) -> Vec<(String, ProjectIcon, bool)> {
    let mut statement = store
        .conn
        .prepare("SELECT id,icon,pinned FROM projects ORDER BY id")
        .unwrap();
    statement
        .query_map([], |r| {
            Ok((r.get(0)?, ProjectIcon::from(r.get::<_, String>(1)?), r.get(2)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_restart_keeps_a_fork_and_the_sides_moves_copies_and_icons_around_it() {
    let store = store_in_temp("fork-restart");
    project(&store);
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute("UPDATE turns SET answer='Monday' WHERE thread_id='parent'", [])
        .unwrap();
    save_copy_and_actions(&store);
    store
        .conn
        .execute(
            "UPDATE threads SET moved_from_cwd='/work/Old',moved_from_folder=?1 WHERE id='parent'",
            [MOVED_FROM],
        )
        .unwrap();
    open_side(&store, 1);
    store
        .conn
        .execute_batch("UPDATE projects SET icon='terminal',pinned=1 WHERE id='p-notes';")
        .unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    assert_eq!(
        icons(&store),
        [
            ("p-book".to_owned(), ProjectIcon::Folder, false),
            ("p-notes".to_owned(), ProjectIcon::Terminal, true)
        ]
    );
    check_copy_and_actions(&store);
    check_moved_from(&store);
    assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
    let (fork, origin) = store.fork_thread(&request('a'), 15).unwrap();
    assert_eq!(origin.point.turn, 1);
    store.close().unwrap();
    let store = Store::open(&path, 20).unwrap();
    let saved = store.get_thread(&fork).unwrap().unwrap();
    assert_eq!(saved.fork.unwrap().thread, "parent");
    assert_eq!(saved.turns[0].answer, "Monday");
    assert_eq!(icons(&store)[1].1, ProjectIcon::Terminal);
    assert_eq!(store.fork_thread(&request('a'), 21).unwrap().0, fork);
}

#[test]
fn fork_before_message_and_steer_keep_only_preceding_history_and_preserve_steer_timestamps() {
    use crowbar_protocol::lever::{ForkMessage, ForkPoint};

    let store = store_in_temp("fork-before-edit");
    project(&store);
    store
        .conn
        .execute(
            "UPDATE turns SET answer='Prefix one. Prefix two. Rest.' WHERE thread_id='parent' AND turn_number=1",
            [],
        )
        .unwrap();
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO steers(thread_id,turn_number,text,at,seq,created_at) VALUES
             ('parent',1,'First nudge',12,1,100),
             ('parent',1,'Second nudge',24,2,200)",
            [],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
             VALUES ('parent',2,'Second question','Second answer','done',300,310)",
            [],
        )
        .unwrap();

    let saved_parent = store.get_thread("parent").unwrap().unwrap();
    assert_eq!(saved_parent.turns[0].steered.len(), 2);
    assert_eq!(saved_parent.turns[0].steered[0].created_at, 100);
    assert_eq!(saved_parent.turns[0].steered[1].created_at, 200);

    let before_turn_2 = ForkThread {
        thread: "parent".into(),
        key: "a".repeat(32),
        point: Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        }),
        before: true,
    };
    let (fork_id, origin) = store.fork_thread(&before_turn_2, 400).unwrap();
    assert_eq!(
        origin.point,
        ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        }
    );
    assert!(origin.before);
    assert_eq!(origin.inherited_turns(), 1);
    assert_eq!(store.fork_thread(&before_turn_2, 401).unwrap().0, fork_id);
    assert!(
        store
            .fork_thread(
                &ForkThread {
                    before: false,
                    ..before_turn_2.clone()
                },
                401
            )
            .is_err()
    );
    let forked = store.get_thread(&fork_id).unwrap().unwrap();
    assert_eq!(forked.turns.len(), 1);
    assert_eq!(forked.turns[0].turn, 1);
    assert_eq!(forked.turns[0].answer, "Prefix one. Prefix two. Rest.");
    assert_eq!(forked.turns[0].steered.len(), 2);
    assert!(forked.fork.as_ref().unwrap().before);

    let before_steer_0 = ForkThread {
        thread: "parent".into(),
        key: "b".repeat(32),
        point: Some(ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(0),
        }),
        before: true,
    };
    let (s0_id, s0_origin) = store.fork_thread(&before_steer_0, 402).unwrap();
    assert_eq!(
        s0_origin.point,
        ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(0),
        }
    );
    assert!(s0_origin.before);
    assert!(
        store
            .fork_thread(
                &ForkThread {
                    thread: "parent".into(),
                    key: "b".repeat(32),
                    point: Some(ForkPoint {
                        turn: 1,
                        message: ForkMessage::Message,
                    }),
                    before: false,
                },
                402
            )
            .is_err()
    );
    let s0 = store.get_thread(&s0_id).unwrap().unwrap();
    assert_eq!(s0.turns.len(), 1);
    assert_eq!(s0.turns[0].answer, "Prefix one. ");
    assert!(s0.turns[0].steered.is_empty());

    let before_steer_1 = ForkThread {
        thread: "parent".into(),
        key: "c".repeat(32),
        point: Some(ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(1),
        }),
        before: true,
    };
    let (s1_id, s1_origin) = store.fork_thread(&before_steer_1, 403).unwrap();
    assert_eq!(
        s1_origin.point,
        ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(1),
        }
    );
    assert!(s1_origin.before);
    let s1 = store.get_thread(&s1_id).unwrap().unwrap();
    assert_eq!(s1.turns.len(), 1);
    assert_eq!(s1.turns[0].answer, "Prefix one. Prefix two. ");
    assert_eq!(s1.turns[0].steered.len(), 1);
    assert_eq!(s1.turns[0].steered[0].text, "First nudge");
    assert_eq!(s1.turns[0].steered[0].created_at, 100);

    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 405).unwrap();
    assert_eq!(reopened.fork_thread(&before_turn_2, 406).unwrap().0, fork_id);
    assert!(
        reopened
            .fork_thread(
                &ForkThread {
                    before: false,
                    ..before_turn_2.clone()
                },
                406
            )
            .is_err()
    );
    let reloaded = reopened.get_thread(&s0_id).unwrap().unwrap();
    assert!(reloaded.fork.as_ref().unwrap().before);
    assert_eq!(reloaded.fork.as_ref().unwrap().point, before_steer_0.point.unwrap());

    reopened
        .conn
        .execute(
            "UPDATE turns SET state='failed', answer='' WHERE thread_id='parent' AND turn_number=1",
            [],
        )
        .unwrap();
    let after_failed = ForkThread {
        thread: "parent".into(),
        key: "g".repeat(32),
        point: Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        }),
        before: true,
    };
    let (after_failed_id, after_failed_origin) = reopened.fork_thread(&after_failed, 407).unwrap();
    assert!(after_failed_origin.before);
    assert_eq!(after_failed_origin.point.turn, 2);
    assert_eq!(reopened.get_thread(&after_failed_id).unwrap().unwrap().turns.len(), 1);

    for invalid in [
        ForkThread {
            thread: "parent".into(),
            key: "d".repeat(32),
            point: Some(ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            }),
            before: true,
        },
        ForkThread {
            thread: "parent".into(),
            key: "e".repeat(32),
            point: Some(ForkPoint {
                turn: 1,
                message: ForkMessage::Reply,
            }),
            before: true,
        },
        ForkThread {
            thread: "parent".into(),
            key: "f".repeat(32),
            point: None,
            before: true,
        },
    ] {
        assert!(reopened.fork_thread(&invalid, 408).is_err());
    }
}

#[test]
fn a_fork_keeps_the_sender_of_each_message_in_the_history_it_copies() {
    use crowbar_protocol::lever::MessageSender;

    let store = store_in_temp("fork-sender");
    project(&store);
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    let sender = MessageSender {
        thread: "cover".into(),
        title: "Check the cover".into(),
        turn: 4,
    };
    let second = MessageSender {
        turn: 7,
        ..sender.clone()
    };
    store
        .conn
        .execute(
            "UPDATE turns SET sender=?1,answer='Monday' WHERE thread_id='parent' AND turn_number=1",
            [serde_json::to_string(&sender).unwrap()],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO steers(thread_id,turn_number,text,at,seq,created_at,sender)
         VALUES ('parent',1,'Include the cover',0,1,10,?1)",
            [serde_json::to_string(&second).unwrap()],
        )
        .unwrap();
    let (fork, _) = store.fork_thread(&request('b'), 15).unwrap();
    let record = store.get_thread(&fork).unwrap().unwrap();
    assert_eq!(record.turns[0].sender.as_ref(), Some(&sender));
    assert_eq!(record.turns[0].steered[0].sender.as_ref(), Some(&second));
}

#[test]
fn native_history_cannot_lose_the_sender_of_a_side_or_fork_message() {
    for sent in [false, true] {
        let store = store_in_temp("native-sender");
        project(&store);
        store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
        store
            .conn
            .execute(
                "UPDATE turns SET sender=?1,answer='Ready',continuation_ref='turn-1' WHERE thread_id='parent'",
                [sent.then_some(r#"{"thread":"index","title":"Check the book","turn":3}"#)],
            )
            .unwrap();
        let (fork, _) = store.fork_thread(&request('a'), 14).unwrap();
        open_side(&store, 1);
        assert_eq!(
            store.native_side("aside", "claude-code").unwrap().is_some(),
            !sent,
            "Side"
        );
        assert_eq!(
            store
                .native_fork(&fork, 2, "claude-code", crate::excerpts::MAX_HANDOFF_BYTES)
                .unwrap()
                .is_some(),
            !sent,
            "Fork"
        );
    }
}
