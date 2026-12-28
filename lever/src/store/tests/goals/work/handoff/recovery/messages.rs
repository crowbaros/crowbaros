use super::*;
use crate::store::{DiscussionScope, NewTaskMessage, PostResult};
use crowbar_protocol::lever::TaskMessage;

const QUOTE: &str = "The ford leads to a meadow.";
const ORDINARY: &str = "Check the map.";

fn participants() -> (Tree, [DiscussionScope; 2]) {
    let (tree, _, [goal, _]) = setup("goal-message-sources");
    start(&tree, &message(&goal, 1, "read")).unwrap();
    let mut request = tree.request("book", 2, &TaskReport::Group);
    request.messages = true;
    let plans = ["writer", "reader"].map(|child| ordinary(child, "full-access"));
    let (_, tasks) = tree
        .store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
    let scopes = [0, 1].map(|i| DiscussionScope {
        parent: "book".into(),
        sender: tree.child(&tasks[i].id),
        group: tasks[i].group.clone(),
    });
    (tree, scopes)
}

fn post(key: &str, text: &str) -> NewTaskMessage {
    NewTaskMessage {
        group: None,
        key: key.into(),
        to: "group".into(),
        text: text.into(),
        kind: Default::default(),
        reply_to: None,
    }
}

fn send(tree: &Tree, sender: &DiscussionScope, post: &NewTaskMessage) -> TaskMessage {
    let (PostResult::Sent(message), _) = tree.store.post_message(sender, &folder(), post).unwrap() else {
        panic!("expected a message")
    };
    message
}

#[test]
fn goal_handoff_relay_a_message_and_its_readers_wait_depend_only_on_notes_known_at_send_time() {
    let (tree, [writer, reader]) = participants();
    let first = fact(&tree, QUOTE, 5);
    let later = fact(&tree, "The gorge is deep.", 6);
    let look = |note| tree.store.remember_goal_notes("writer", 1, &[note]).unwrap();
    look(first.clone());
    let quoted = post("ford", QUOTE);
    let original = send(&tree, &writer, &quoted);
    look(later.clone());
    look(first.clone());
    tree.store.forget_note("p-book", &later.0, later.1).unwrap();
    assert_eq!(send(&tree, &writer, &quoted), original);
    let pending = tree
        .store
        .read_discussion(&reader, &folder(), 0, true, &["writer"])
        .unwrap()
        .unwrap();
    assert_eq!(pending.messages[0].id, original.id);
    assert!(!pending.messages[0].text.contains(QUOTE));
    assert!(tree.store.note_reader("reader", 1).unwrap().is_none());
    let page = tree.store.discussion(&reader, &folder()).unwrap().unwrap();
    assert_eq!(page.messages, [original]);
    let mut planned = planned_wait(QUOTE);
    planned.thread_id = "reader".into();
    tree.store.insert_wait_on(&planned, Some(1), &[]).unwrap();
    assert!(tree.store.wait_plan_visible("reader", &planned.id, &[]).unwrap());
    assert!(
        !tree
            .store
            .wait_plan_visible("reader", &planned.id, &["writer"])
            .unwrap()
    );
    assert!(
        tree.text("SELECT spec FROM waits WHERE id=?1", &planned.id)
            .contains(QUOTE)
    );
    tree.store.forget_note("p-book", &first.0, first.1).unwrap();
    assert!(!tree.store.wait_plan_visible("reader", &planned.id, &[]).unwrap());
    assert!(
        !tree
            .text("SELECT spec FROM waits WHERE id=?1", &planned.id)
            .contains(QUOTE)
    );
    tree.close();
}

#[test]
fn goal_handoff_relay_a_withheld_message_moves_the_cursor_without_protecting_the_readers_own_work() {
    let (tree, [writer, reader]) = participants();
    let note = fact(&tree, QUOTE, 5);
    let ordinary = post("map", ORDINARY);
    let before = send(&tree, &writer, &ordinary);
    tree.store
        .remember_goal_notes("writer", 1, std::slice::from_ref(&note))
        .unwrap();
    let protected = send(&tree, &writer, &post("ford", QUOTE));
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    assert_eq!(send(&tree, &writer, &ordinary), before);
    assert!(!tree.store.waiting_for_message(&reader, before.id));
    let page = tree.store.discussion(&reader, &folder()).unwrap().unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.messages[0], before);
    let withheld = &page.messages[1];
    assert_eq!(withheld.id, protected.id);
    assert_eq!(withheld.sender, protected.sender);
    assert!(!withheld.text.contains(QUOTE) && withheld.text.contains("note"));
    assert!(tree.store.waiting_for_message(&reader, withheld.id));
    assert!(tree.store.note_reader("reader", 1).unwrap().is_none());
    assert_eq!(send(&tree, &reader, &post("reply", ORDINARY)).text, ORDINARY);
    assert!(tree.store.note_reader("reader", 1).unwrap().is_none());
    tree.close();
}

#[test]
fn goal_handoff_relay_an_identical_receipt_retry_rechecks_the_notes_before_returning_text() {
    let (tree, [writer, _]) = participants();
    let note = fact(&tree, QUOTE, 5);
    tree.store
        .remember_goal_notes("writer", 1, std::slice::from_ref(&note))
        .unwrap();
    let quoted = post("ford", QUOTE);
    let original = send(&tree, &writer, &quoted);
    assert_eq!(send(&tree, &writer, &quoted), original);
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    let (PostResult::Refused(reason), None) = tree.store.post_message(&writer, &folder(), &quoted).unwrap() else {
        panic!("expected a refusal")
    };
    assert!(reason.contains("note") && !reason.contains(QUOTE));
    tree.close();
}
