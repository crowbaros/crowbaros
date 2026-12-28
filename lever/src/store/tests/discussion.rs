use super::*;
use crowbar_protocol::lever::{TaskChild, TaskMessage, TaskMessageKind};
use serde_json::json;

impl Store {
    pub(super) fn discussion(
        &self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
    ) -> Result<Option<DiscussionPage>, String> {
        self.read_discussion(scope, folder, 0, false, &[])
    }

    pub(super) fn post_message(
        &self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
        post: &NewTaskMessage,
    ) -> Result<(PostResult, Option<crowbar_protocol::lever::TaskSummary>), String> {
        self.post_task_message(scope, folder, post, &[])
    }
}

fn group() -> Store {
    let store = three_assignments_with_queued_questions();
    store
        .conn
        .execute_batch(
            "UPDATE task_groups SET folder_id='folder';
         INSERT INTO task_discussions(group_id) VALUES ('group');
         UPDATE threads SET harness_instance=id,model='example',effort='high' WHERE id<>'parent';
         UPDATE tasks SET effort='high';
         UPDATE turns SET origin='assignment' WHERE thread_id<>'parent';",
        )
        .unwrap();
    let mode = crate::harness::LIMITED_ACCESS.id();
    for statement in [
        "UPDATE tasks SET access=?1",
        "UPDATE threads SET mode=?1 WHERE id<>'parent'",
        "UPDATE turns SET mode=?1 WHERE thread_id<>'parent'",
    ] {
        store.conn.execute(statement, [&mode]).unwrap();
    }
    store
}

fn move_third_to_another_group(store: &Store) {
    store.conn.execute_batch("INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at,folder_id)
                                VALUES ('other','parent',1,'other','hash','collecting',10,'folder');
                              INSERT INTO task_discussions(group_id) VALUES ('other');
                              UPDATE tasks SET group_id='other',position=0 WHERE child_thread='three';").unwrap();
}

fn folder() -> CheckedFolder {
    CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    }
}

fn member(thread: &str) -> DiscussionScope {
    DiscussionScope {
        group: "group".into(),
        parent: "parent".into(),
        sender: TaskChild {
            thread: thread.into(),
            turn: 1,
        },
    }
}

fn post(key: usize, to: &str) -> NewTaskMessage {
    NewTaskMessage {
        group: None,
        key: key.to_string(),
        to: to.into(),
        kind: TaskMessageKind::Message,
        text: "Read the note".into(),
        reply_to: None,
    }
}

fn send(store: &Store, from: &str, post: &NewTaskMessage) -> TaskMessage {
    let (PostResult::Sent(entry), Some(update)) = store.post_message(&member(from), &folder(), post).unwrap() else {
        panic!("expected a message")
    };
    assert_eq!(update.discussion.unwrap().messages.last(), Some(&entry));
    entry
}

fn page(store: &Store, thread: &str) -> DiscussionPage {
    store.discussion(&member(thread), &folder()).unwrap().unwrap()
}

#[test]
fn only_participants_and_the_parent_see_direct_messages_and_retries_are_idempotent() {
    let peers = ["parent", "one", "two", "three"];
    for sender in peers {
        let store = group();
        for (key, to) in peers.into_iter().chain(["group", "outside"]).enumerate() {
            let mut post = post(key, to);
            if sender == to || to == "outside" {
                assert!(matches!(
                    store.post_message(&member(sender), &folder(), &post).unwrap(),
                    (PostResult::Refused(_), None)
                ));
                continue;
            }
            let saved = send(&store, sender, &post);
            let (PostResult::Sent(retry), None) = store.post_message(&member(sender), &folder(), &post).unwrap() else {
                panic!()
            };
            assert_eq!(saved, retry);
            post.text.push('!');
            assert!(matches!(
                store.post_message(&member(sender), &folder(), &post).unwrap(),
                (PostResult::Refused(_), None)
            ));
            for reader in peers {
                let visible = reader == "parent" || reader == sender || reader == to || to == "group";
                assert_eq!(store.waiting_for_message(&member(reader), saved.id - 1), !visible);
                assert!(store.waiting_for_message(&member(reader), saved.id));
                assert_eq!(
                    page(&store, reader).messages.contains(&saved),
                    visible,
                    "{sender} -> {to}, {reader}"
                );
            }
            assert!(
                store.task_history("parent", None).unwrap().tasks[0]
                    .discussion
                    .as_ref()
                    .unwrap()
                    .messages
                    .contains(&saved)
            );
        }
    }
}

#[test]
fn deleting_a_recipient_removes_dependent_relays_and_preserves_the_next_message_number() {
    let store = group();
    let direct = send(&store, "one", &post(1, "two"));
    let mut relay = post(2, "group");
    relay.reply_to = Some(direct.id);
    let relayed = send(&store, "two", &relay);
    let mut reply = post(3, "one");
    reply.reply_to = Some(relayed.id);
    send(&store, "three", &reply);
    let kept = send(&store, "three", &post(4, "group"));
    let before = store.group_tasks("parent", "group").unwrap().remove(0);
    let changes = store.delete_thread("two", 20).unwrap();
    let (_, first) = changes.into_iter().find(|(_, task)| task.position == 0).unwrap();
    assert!(first.supersedes(&before));
    assert!(!before.supersedes(&first));
    assert_eq!(first.discussion.unwrap().messages, std::slice::from_ref(&kept));
    assert_eq!(page(&store, "one").messages, [kept]);
    assert_eq!(send(&store, "one", &post(5, "group")).id, 5);
}

#[test]
fn a_question_only_accepts_one_parent_answer_and_private_relays_keep_the_origin_and_bound() {
    let store = group();
    let mut q = post(1, "parent");
    q.kind = TaskMessageKind::Question;
    let set = |state: &str| {
        store
            .conn
            .execute("UPDATE turns SET state=?1 WHERE thread_id='parent'", [state])
            .unwrap()
    };
    set("done");
    let (PostResult::Refused(reason), None) = store.post_message(&member("one"), &folder(), &q).unwrap() else {
        panic!("expected a refusal")
    };
    assert!(reason.contains("finished its turn"), "{reason}");
    set("working");
    let first = send(&store, "one", &q);
    set("done");
    assert!(matches!(
        store.post_message(&member("one"), &folder(), &q).unwrap(),
        (PostResult::Sent(retry), None) if retry == first
    ));
    set("working");
    let mut answer = post(2, "one");
    answer.kind = TaskMessageKind::Answer;
    answer.reply_to = Some(first.id);
    for thread in ["two", "three", "one"] {
        assert!(matches!(
            store.post_message(&member(thread), &folder(), &answer).unwrap(),
            (PostResult::Refused(_), None)
        ));
    }
    let mut last = send(&store, "parent", &answer);
    answer.key.push('x');
    assert!(matches!(
        store.post_message(&member("parent"), &folder(), &answer).unwrap(),
        (PostResult::Refused(_), None)
    ));
    for (from, to) in [("one", "two"), ("two", "three"), ("three", "one")] {
        let mut relay = post(last.id as usize + 1, to);
        relay.reply_to = Some(last.id);
        last = send(&store, from, &relay);
        assert_eq!(last.sender, member(from).sender);
        assert_eq!(last.origin, first.sender);
    }
    let mut extra = post(6, "three");
    extra.reply_to = Some(last.id);
    let (PostResult::Refused(_), Some(update)) = store.post_message(&member("one"), &folder(), &extra).unwrap() else {
        panic!()
    };
    assert!(update.discussion.unwrap().limited);
    assert!(page(&store, "one").limited);
    assert!(!page(&store, "parent").open);
    assert_eq!(page(&store, "parent").messages.len(), 5);
    assert!(matches!(
        store
            .post_message(&member("two"), &folder(), &post(7, "group"))
            .unwrap(),
        (PostResult::Refused(_), None)
    ));
    let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
    store.stop_group(&stop, 20).unwrap();
    assert!(store.discussion(&member("one"), &folder()).unwrap().is_none());
    assert_eq!(page(&store, "parent").messages.len(), 5);
}

#[test]
fn messages_without_reply_links_still_have_a_group_budget_and_survive_restart_until_deleted() {
    let store = group();
    let path = store.path().to_owned();
    for index in 0..12 {
        send(&store, ["one", "two"][index % 2], &post(index, "group"));
    }
    let before = store.group_tasks("parent", "group").unwrap().remove(0);
    let (PostResult::Refused(_), Some(update)) = store
        .post_message(&member("three"), &folder(), &post(13, "group"))
        .unwrap()
    else {
        panic!()
    };
    assert!(update.supersedes(&before));
    assert!(!before.supersedes(&update));
    assert!(page(&store, "parent").limited);
    store.conn.execute_batch("UPDATE task_groups SET delivery='suppressed'; UPDATE tasks SET ended_at=21,state='done'; UPDATE turns SET state='done',ended_at=21;").unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 22).unwrap();
    assert_eq!(page(&store, "parent").messages.len(), 12);
    let changing = store.delete_thread("two", 23).unwrap();
    let latest = changing.into_iter().find(|(_, task)| task.position == 0).unwrap().1;
    let saved = page(&store, "parent");
    assert_eq!(saved.messages.len(), 6);
    assert_eq!(saved.messages, latest.discussion.unwrap().messages);
    assert!(!saved.open && saved.limited);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn membership_requires_the_same_live_attached_assignment_and_folder() {
    let store = group();
    assert!(page(&store, "one").open);
    let mut wrong = folder();
    wrong.identity.push('x');
    assert!(store.discussion(&member("one"), &wrong).unwrap().is_none());
    let mut previous = member("two");
    previous.sender.turn += 1;
    assert!(store.discussion(&previous, &folder()).unwrap().is_none());
    move_third_to_another_group(&store);
    for (thread, group) in [("one", "other"), ("three", "group"), ("outside", "group")] {
        let scope = DiscussionScope {
            group: group.into(),
            ..member(thread)
        };
        assert!(store.discussion(&scope, &folder()).unwrap().is_none());
        assert!(matches!(
            store.post_message(&scope, &folder(), &post(1, "group")).unwrap(),
            (PostResult::Refused(_), None)
        ));
    }
    assert!(store.promote("one", "first").unwrap().pop().unwrap().1.independent);
    assert!(store.discussion(&member("one"), &folder()).unwrap().is_none());
    assert!(matches!(
        store.post_message(&member("two"), &folder(), &post(1, "one")).unwrap(),
        (PostResult::Refused(_), None)
    ));
    discard(store);
    for change in [
        "UPDATE tasks SET stop_scope='task' WHERE child_thread='two'",
        "UPDATE turns SET origin=NULL WHERE thread_id='two'",
        "UPDATE threads SET mode='full-access' WHERE id='two'",
        "DELETE FROM task_discussions",
    ] {
        let store = group();
        move_third_to_another_group(&store);
        assert!(store.promote("one", "first").unwrap().pop().unwrap().1.independent);
        assert!(page(&store, "two").open);
        store.conn.execute_batch(change).unwrap();
        assert!(
            store.discussion(&member("two"), &folder()).unwrap().is_none(),
            "{change}"
        );
        discard(store);
    }
}

#[test]
fn one_rule_of_membership_holds_for_every_access_but_for_the_mode_of_an_ordinary_member() {
    let modes = [
        "UPDATE tasks SET access='full-access' WHERE child_thread='two'",
        "UPDATE threads SET mode='ask-first' WHERE id='two'",
        "UPDATE turns SET mode='ask-first' WHERE thread_id='two'",
    ];
    let leaves = [
        "UPDATE tasks SET stop_scope='task' WHERE child_thread='two'",
        "UPDATE tasks SET ended_at=12,state='done' WHERE child_thread='two'",
        "UPDATE tasks SET instance='other' WHERE child_thread='two'",
        "UPDATE tasks SET model='other' WHERE child_thread='two'",
        "UPDATE tasks SET effort='low' WHERE child_thread='two'",
        "UPDATE threads SET archived=1 WHERE id='two'",
        "UPDATE turns SET origin=NULL WHERE thread_id='two'",
        "UPDATE turns SET state='done',ended_at=12 WHERE thread_id='two'",
        "UPDATE task_groups SET stopped=1,delivery='suppressed'",
        "DELETE FROM task_discussions",
    ];
    for limit in ["parent", "files-only", "commands", "commands-with-scratch"] {
        for (change, stays) in std::iter::once(("", true))
            .chain(modes.map(|change| (change, limit == "parent")))
            .chain(leaves.map(|change| (change, false)))
        {
            let store = group();
            store
                .conn
                .execute("UPDATE tasks SET limited_to=?1 WHERE child_thread='two'", [limit])
                .unwrap();
            store.conn.execute_batch(change).unwrap();
            let case = format!("{limit}: {change}");
            assert_eq!(
                store.discussion(&member("two"), &folder()).unwrap().is_some(),
                stays,
                "{case}"
            );
            let listed = store
                .discussion(&member("parent"), &folder())
                .unwrap()
                .is_some_and(|page| page.open && page.members.contains(&member("two").sender));
            assert_eq!(listed, stays, "{case}");
            discard(store);
        }
    }
}

#[test]
fn members_that_work_talk_whatever_the_groups_report_waits_for_until_the_group_is_closed() {
    for (change, open) in [
        ("UPDATE task_groups SET delivery='collecting'", true),
        ("UPDATE task_groups SET delivery='held'", true),
        ("UPDATE task_groups SET delivery='held',on_hold=1", true),
        ("UPDATE task_groups SET delivery='suppressed'", false),
        ("UPDATE task_groups SET delivery='suppressed',stopped=1", false),
        (
            "UPDATE task_groups SET delivery='held'; UPDATE threads SET waits_stopped=1 WHERE id='parent'",
            false,
        ),
    ] {
        for report in ["each", "group"] {
            let store = group();
            store
                .conn
                .execute_batch(&format!(
                    "UPDATE tasks SET state='interrupted',ended_at=12 WHERE child_thread='one';
                     UPDATE turns SET state='interrupted',ended_at=12 WHERE thread_id='one';
                     UPDATE task_groups SET report='{report}'; {change};"
                ))
                .unwrap();
            let case = format!("{report} {change}");
            let own = store.discussion(&member("two"), &folder()).unwrap();
            assert_eq!(own.is_some(), open, "{case}");
            assert!(store.discussion(&member("one"), &folder()).unwrap().is_none(), "{case}");
            let seen = page(&store, "parent");
            assert_eq!(seen.open, open, "{case}");
            assert!(!seen.members.contains(&member("one").sender), "{case}");
            if !change.contains("waits_stopped") {
                for reader in ["two", "parent"] {
                    assert_eq!(store.waiting_for_message(&member(reader), 0), open, "{case} {reader}");
                }
            }
            for (key, to) in ["three", "parent", "group", "one"].into_iter().enumerate() {
                let (result, _) = store.post_message(&member("two"), &folder(), &post(key, to)).unwrap();
                let sent = matches!(result, PostResult::Sent(_));
                assert_eq!(sent, open && to != "one", "{case} {to}");
            }
        }
    }
}

#[test]
fn a_seat_is_the_open_attached_assignment_of_that_very_turn() {
    let store = group();
    let seat = |thread: &str, turn: u64| {
        store
            .discussion_seat(&TaskChild {
                thread: thread.into(),
                turn,
            })
            .unwrap()
    };
    let expected = |exchanges| {
        Some(DiscussionSeat {
            parent: "parent".into(),
            group: "group".into(),
            exchanges,
        })
    };
    assert_eq!(seat("one", 1), expected(true));
    assert_eq!(seat("one", 2), None);
    assert_eq!(seat("parent", 1), None);
    store.conn.execute_batch("DELETE FROM task_discussions").unwrap();
    assert_eq!(seat("one", 1), expected(false));
    store.promote("one", "first").unwrap();
    assert_eq!(seat("one", 1), None);
    store
        .conn
        .execute_batch("UPDATE tasks SET ended_at=12,state='done' WHERE child_thread='two'")
        .unwrap();
    assert_eq!(seat("two", 1), None);
    assert_eq!(seat("three", 1), expected(false));
}

#[test]
fn inheritance_selects_only_completed_person_and_agent_text() {
    let store = group();
    store
        .conn
        .execute_batch(
            "UPDATE turns SET state='done',answer='A',ended_at=10 WHERE thread_id='parent';
         INSERT INTO thoughts(id,at,thread_id,turn_number,text,seq) VALUES ('thought',0,'parent',1,'private',1);
         INSERT INTO acts(id,thread_id,turn_number,harness_call_id,kind,title,state,detail,seq)
            VALUES ('tool','parent',1,'id','read','Read','done','private',2);
         INSERT INTO turns(thread_id,turn_number,message,state,created_at,images,documents,shares,origin)
           VALUES ('parent',2,'image','done',11,'[]',NULL,NULL,NULL),
                  ('parent',3,'document','done',12,NULL,'[]',NULL,NULL),
                  ('parent',4,'share','done',13,NULL,NULL,'[]',NULL),
                  ('parent',5,'report','done',14,NULL,NULL,NULL,'review'),
                  ('parent',7,'interrupted','interrupted',16,NULL,NULL,NULL,NULL),
                  ('parent',8,'Another turn','done',17,NULL,NULL,NULL,NULL),
                  ('parent',9,'private input','done',18,NULL,NULL,NULL,NULL),
                  ('parent',10,'permission','done',19,NULL,NULL,NULL,NULL),
                  ('parent',11,'redirected','done',20,NULL,NULL,NULL,NULL),
                  ('parent',12,'<shared-clipboard>draft</shared-clipboard>','done',21,NULL,NULL,NULL,NULL),
                  ('parent',13,'current','working',22,NULL,NULL,NULL,NULL);
         INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,state,answer,seq)
           VALUES ('input','parent',9,'request_secret','Example','[]','answered','provided',1),
                  ('access','parent',10,'permission','Example','[]','answered','once',1);
         INSERT INTO steers(thread_id,seq,turn_number,text,at,created_at) VALUES ('parent',1,11,'Follow this',1,21);",
        )
        .unwrap();
    assert_eq!(
        store.parent_history("parent", 13).unwrap(),
        json!([
            {"turn":1,"person":"Read","agent":"A"},{"turn":8,"person":"Another turn","agent":""}
        ])
    );
}

#[test]
fn inherited_turns_fit_the_prompt_after_json_escaping_and_keep_their_order() {
    let store = group();
    for turn in 2..=10 {
        store.conn.execute(
            "INSERT INTO turns(thread_id,turn_number,message,state,created_at) VALUES ('parent',?1,'Read','done',?1)",
            [turn],
        ).unwrap();
    }
    let history = || store.parent_history("parent", 11).unwrap();
    let recent = history();
    let turns: Vec<_> = recent
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["turn"].as_u64().unwrap())
        .collect();
    assert_eq!(turns, (3..=10).collect::<Vec<_>>());
    for count in 1..=8 {
        let mut expected = json!(&recent.as_array().unwrap()[8 - count..]);
        expected[count - 1]["person"] = json!("");
        let room = 16 * 1024 - expected.to_string().len();
        for (symbol, width) in [("a", 1), ("é", 2), ("@", 6), ("$", 6), ("<", 6), (">", 6)] {
            let exact = symbol.repeat(room / width) + &"a".repeat(room % width);
            expected[count - 1]["person"] = json!(exact);
            for extra in ["", "a"] {
                store
                    .conn
                    .execute(
                        "UPDATE turns SET message=?1 WHERE thread_id='parent' AND turn_number=10",
                        [exact.clone() + extra],
                    )
                    .unwrap();
                let selected = history();
                let size = crate::format::escape_prompt_json(&selected.to_string()).len();
                assert!(size <= 16 * 1024, "{count} turns, {symbol}: {size}");
                if extra.is_empty() {
                    assert_eq!(size, 16 * 1024);
                    assert!(selected == expected, "{count} turns, {symbol}");
                }
            }
        }
    }
}

#[test]
fn promotion_keeps_the_read_only_profile_after_parent_deletion_but_removes_membership() {
    let store = group();
    let session = store.limited_session("one", "one").unwrap().unwrap();
    assert!(session.collaborate);
    let post = post(1, "two");
    send(&store, "one", &post);
    assert!(store.promote("one", "first").unwrap().pop().unwrap().1.independent);
    for deleted in [false, true] {
        if deleted {
            store.delete_thread("parent", 20).unwrap();
        }
        assert_eq!(store.limited_session("one", "one").unwrap().as_ref(), Some(&session));
        assert!(store.discussion(&member("one"), &folder()).unwrap().is_none());
        assert!(matches!(
            store.post_message(&member("one"), &folder(), &post).unwrap(),
            (PostResult::Refused(_), None)
        ));
    }
}

#[test]
fn children_of_a_group_without_a_discussion_stay_out_of_one() {
    let store = group();
    let path = store.path().to_owned();
    store.promote("one", "first").unwrap();
    store.close().unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         DELETE FROM task_discussions;
         UPDATE promotions SET discussion_profile=0;",
    )
    .unwrap();
    drop(db);
    for now in [21, 22] {
        let store = Store::open(&path, now).unwrap();
        let tasks = store.group_tasks("parent", "group").unwrap();
        assert_eq!(tasks.len(), 3);
        assert!(tasks[0].independent && !tasks[1].independent);
        assert!(tasks.iter().all(|t| t.discussion.is_none()));
        for id in ["one", "two", "three"] {
            assert!(!store.limited_session(id, id).unwrap().unwrap().collaborate);
            assert!(store.discussion(&member(id), &folder()).unwrap().is_none());
        }
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn assignments_are_held_to_the_exact_folder_they_were_given() {
    use crate::store::records::TaskEvidence;
    let store = group();
    store
        .conn
        .execute("UPDATE task_groups SET folder_id='41:257:9'", [])
        .unwrap();
    let task: String = store
        .conn
        .query_row("SELECT id FROM tasks WHERE child_thread='one'", [], |row| row.get(0))
        .unwrap();
    for (identity, same) in [
        ("41:257:9", true),
        ("fs-00000000000000a1:257:9", false),
        ("2050:257:9", false),
    ] {
        let folder = CheckedFolder {
            identity: identity.into(),
            ..folder()
        };
        assert_eq!(store.discussion(&member("one"), &folder).unwrap().is_some(), same);
        for (thread, evidence) in [
            ("one", TaskEvidence::Assignment(1)),
            ("parent", TaskEvidence::Handoff(1)),
            ("parent", TaskEvidence::Result(&task)),
            ("parent", TaskEvidence::Discussion("group")),
        ] {
            assert_eq!(store.task_folder_matches(thread, identity, evidence).unwrap(), same);
        }
    }
}

#[test]
fn earlier_turns_name_the_sender_when_an_agent_wrote_the_message() {
    let store = group();
    let sender = json!({"thread":"index","title":"Check the book","turn":1});
    store
        .conn
        .execute(
            "UPDATE turns SET state='done',sender=?1,answer='Ready',ended_at=10 WHERE thread_id='parent'",
            [sender.to_string()],
        )
        .unwrap();
    assert_eq!(
        store.parent_history("parent", 2).unwrap(),
        json!([{
            "turn":1,"sender":sender,"message":"Read","agent":"Ready"
        }])
    );
}
