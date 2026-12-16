use super::*;
use crowbar_lever::channel::PeerProcess;
use rusqlite::Connection;
use serde_json::Value;

#[test]
fn an_unverified_process_cannot_subscribe_to_the_persons_history() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "INSERT INTO threads (id,title,cwd,created_at,updated_at,needs_history)
         VALUES ('t-book','Private draft','/book',1,1,1);",
    )
    .unwrap();
    let stale = PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    for person_socket in [false, true] {
        for peer in [Some(stale), None] {
            for request in [
                json!({"op":"list","watch":true,"archived":true}),
                json!({"op":"watch"}),
                json!({"op":"waits","watch":true}),
                json!({"op":"resume","thread":"t-book"}),
                json!({"op":"send","thread":"t-book","text":"hello"}),
                json!({"op":"send","text":"hello"}),
            ] {
                let outcome = svc.handle_request_from(2, person_socket, false, peer, &request, &mut log);
                assert!(outcome.subscribe.is_none(), "{request}");
                let reply = outcome.reply.unwrap();
                assert_eq!(reply["code"], "refused", "{reply}");
                assert!(!reply.to_string().contains("Private"));
            }
        }
    }
    assert_eq!(handle.spawns(), 0);
    assert!(handle.take_calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_thread_cannot_obtain_history_or_control_from_a_link_on_either_client_socket() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "INSERT INTO projects VALUES ('p-book','Book'),('p-trip','Trip');
         INSERT INTO threads (id,title,cwd,created_at,updated_at,needs_history,project_id,project_state)
         VALUES ('t-book','Private draft','/book',1,1,1,'p-book','matched'),
                ('t-trip','Trip notes','/trip',2,2,0,'p-trip','chosen');",
    )
    .unwrap();
    for person_socket in [false, true] {
        for id in ["t-book", "t-missing", "crowbar-thread://t-book"] {
            for request in [
                json!({"op":"list","watch":true,"archived":true}),
                json!({"op":"watch"}),
                json!({"op":"waits","watch":true,"thread":id}),
                json!({"op":"resume","thread":id}),
                json!({"op":"read-turns","thread":id,"before":10}),
                json!({"op":"read-text","thread":id,"turn":1,"text":"answer","offset":0}),
                json!({"op":"read-attachment","thread":id,"id":"one"}),
                json!({"op":"tasks","thread":id}),
                json!({"op":"transcript","thread":id}),
                json!({"op":"commands","thread":id}),
                json!({"op":"review-targets","thread":id}),
                json!({"op":"send","thread":id,"text":"hello"}),
                json!({"op":"archive","thread":id}),
                json!({"op":"rename","thread":id,"title":"Other"}),
                json!({"op":"delete","thread":id}),
                json!({"op":"stop","thread":id}),
            ] {
                let outcome = svc.handle_thread_request(2, person_socket, "t-trip", &request, &mut log);
                assert!(outcome.subscribe.is_none(), "{request}");
                let reply = outcome.reply.unwrap();
                assert_eq!(reply["code"], "refused", "{request} {reply}");
                assert_eq!(reply["message"], "This thread is unavailable.", "{request}");
                assert!(!reply.to_string().contains("Private"));
            }
        }
        let outcome = svc.handle_request(1, person_socket, false, &json!({"op":"list","watch":true}), &mut log);
        assert!(outcome.subscribe.is_some());
        let list: Value = outcome.reply.unwrap();
        assert_eq!(list["threads"].as_array().unwrap().len(), 2);
        assert!(list.to_string().contains("Private draft"));
    }
    assert_eq!(handle.spawns(), 0);
    assert!(handle.take_calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}
