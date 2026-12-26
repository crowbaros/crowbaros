use super::*;

fn given_by_the_child(db: &rusqlite::Connection, child: &str) {
    db.execute_batch(&format!(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('below','fake','Fake','ask-first','Below','/tmp',4,4);
         INSERT INTO turns (thread_id,turn_number,message,state,origin,created_at)
           VALUES ('below',1,'A brief','working','assignment',4);
         INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at,folder_id,report,within_task)
           SELECT 'given','{child}',1,'below',request_hash,'collecting',4,folder_id,'each',
             (SELECT id FROM tasks WHERE child_thread='{child}') FROM task_groups WHERE id='group';
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
           VALUES ('further','high',0,1,0,'given',0,'fake','example','/tmp','read-only','files-only','working',4,'below',1);",
    ))
    .unwrap();
}

fn state(db: &rusqlite::Connection, child: &str) -> String {
    let query = "SELECT state FROM tasks WHERE child_thread=?1";
    db.query_row(query, [child], |row| row.get(0)).unwrap()
}

#[test]
fn a_child_that_waits_for_its_delegates_keeps_its_task_and_can_be_written_to() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
    given_by_the_child(&db, &child);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(state(&db, &child), "working");
    let write = json!({"op":"send","thread":child,"text":"Go on"});
    let sent = svc.handle_request(1, true, false, &write, &mut log).reply.unwrap();
    assert_eq!((&sent["reply"], &sent["turn"]), (&json!("sent"), &json!(2)), "{sent}");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_task_whose_last_awaited_work_was_stopped_ends_once_its_subagent_has() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
    given_by_the_child(&db, &child);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    svc.on_wake(&mut log);
    handle.push_event(task_helper(&child, "working"));
    svc.on_harness_readable(&mut log);
    let stop = json!({"op":"stop-group","thread":child,"group":"given"});
    let reply = svc.handle_request(1, true, false, &stop, &mut log).reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    svc.on_wake(&mut log);
    assert_eq!(state(&db, &child), "working", "its subagent still works");
    handle.push_event(task_helper(&child, "done"));
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    assert_eq!(state(&db, &child), "stopped");
    svc.shutdown(&mut log).unwrap();
}
