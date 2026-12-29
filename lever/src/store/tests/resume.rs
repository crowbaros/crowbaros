use super::*;
use crate::log::Log;
use crate::service::Service;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use serde_json::{Value, json};
use std::cell::Cell;
use std::time::Duration;

fn history(count: i64) -> Store {
    let store = store_in_temp("resume");
    store
        .conn
        .execute_batch("INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('book','opencode','OpenCode','ask-first','Book','/tmp',1,2);")
        .unwrap();
    store
        .conn
        .execute(
            "WITH RECURSIVE numbers(n) AS (SELECT 1 WHERE ?1>0 UNION ALL SELECT n+1 FROM numbers WHERE n < ?1)
             INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
             SELECT 'book',n,'Question',printf('Answer %d',n),'done',1,2 FROM numbers",
            [count],
        )
        .unwrap();
    store
}

fn reader(store: Store) -> impl FnMut(Value) -> Value {
    let mut log = Log::open(store.path().with_extension("log")).unwrap();
    let socket = store.path().with_extension("sock");
    let mut service = Service::new(
        store,
        None,
        Box::new(crate::factory::ProductionHarnessFactory),
        None,
        None,
        socket,
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
    );
    move |request| {
        service
            .handle_request(1, false, false, &request, &mut log)
            .reply
            .unwrap()
    }
}

fn measured_resume(count: i64) -> i32 {
    thread_local! {
        static ROWS: Cell<[usize; 4]> = const { Cell::new([0; 4]) };
        static STEPS: Cell<i32> = const { Cell::new(0) };
    }
    let store = history(count);
    store
        .conn
        .execute_batch(
            "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
             SELECT 'r-' || turn_number,thread_id,turn_number,'question','First','[]','answered',1 FROM turns;
             INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
             SELECT 'q-' || turn_number,thread_id,turn_number,'Later','dropped',1 FROM turns;
             INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,ended_at,seq)
             SELECT 's-' || turn_number,'opencode',thread_id,turn_number,'session-' || turn_number,'Check','done',1,2,1 FROM turns;
             INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
             SELECT 'g-' || turn_number,'folder',thread_id,turn_number,'caller','hash',1 FROM turns;
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
             SELECT 't-' || turn_number,'high',0,1,0,'g-' || turn_number,0,'one','model','/tmp','read-only','commands','refused',1,2 FROM turns;",
        )
        .unwrap();
    store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_ROW | TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event| {
            if let TraceEvent::Profile(stmt, _) = event {
                STEPS.set(STEPS.get() + stmt.get_status(rusqlite::StatementStatus::VmStep));
            } else if let TraceEvent::Row(stmt) = event {
                let sql = stmt.sql();
                if sql.starts_with("SELECT turn_number,")
                    && let Some(i) = [
                        " FROM live_turns ",
                        " FROM requests ",
                        " FROM queued ",
                        " FROM subagents ",
                    ]
                    .iter()
                    .position(|s| sql.contains(s))
                {
                    let mut counts = ROWS.get();
                    counts[i] += 1;
                    ROWS.set(counts);
                }
            }
        }),
    );
    let mut ask = reader(store);
    ROWS.set([0; 4]);
    STEPS.set(0);
    let reply = ask(json!({"op":"resume","thread":"book"}));
    let turns = reply["turns"].as_array().unwrap();
    assert_eq!(ROWS.get(), [64; 4]);
    assert_eq!(turns.len(), 64);
    assert_eq!(turns[0]["turn"], count - 63);
    assert_eq!(turns[63]["turn"], count);
    assert_eq!(reply["more"], true);
    let steps = STEPS.get();
    let older = ask(json!({"op":"read-turns","thread":"book","before":count - 63}));
    let previous = older["turns"].as_array().unwrap().last().unwrap();
    assert_eq!(previous["turn"], count - 64);
    assert_eq!(previous["requests"][0]["request"], format!("r-{}", count - 64));
    steps
}

#[test]
fn resume_reads_only_the_newest_part_of_a_long_thread() {
    let short = measured_resume(128);
    let long = measured_resume(4096);
    assert!(
        short > 0 && long <= short * 2,
        "{short} steps for 128 turns, {long} for 4096"
    );
}

#[test]
fn resume_counts_actual_turns_and_only_reports_more_when_there_are_older_turns() {
    for count in [0, 1, 64, 65] {
        let store = history(count);
        store
            .conn
            .execute("UPDATE turns SET turn_number=turn_number * 100", [])
            .unwrap();
        let reply = reader(store)(json!({"op":"resume","thread":"book"}));
        let turns = reply["turns"].as_array().unwrap();
        assert_eq!(turns.len(), count.min(64) as usize);
        assert_eq!(reply.get("more").is_some(), count > 64);
        if count > 0 {
            assert_eq!(turns.last().unwrap()["turn"], count * 100);
        }
    }
}

#[test]
fn resume_keeps_the_whole_span_back_to_each_kind_of_live_turn() {
    for sql in [
        "UPDATE turns SET state='working',ended_at=NULL WHERE turn_number=3",
        "INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
         VALUES ('s','opencode','book',3,'session','Check','working',1,1)",
        "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
         VALUES ('r','book',3,'question','First','[]','waiting',1)",
        "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
         VALUES ('q','book',3,'Later','queued',1)",
    ] {
        let store = history(130);
        store.conn.execute_batch(sql).unwrap();
        let mut ask = reader(store);
        let reply = ask(json!({"op":"resume","thread":"book"}));
        let turns = reply["turns"].as_array().unwrap();
        assert_eq!(turns[0]["turn"], 3, "{sql}");
        assert_eq!(turns.len(), 128, "{sql}");
        assert_eq!(reply["more"], true);
        let older = ask(json!({"op":"read-turns","thread":"book","before":3}));
        assert_eq!(older["turns"].as_array().unwrap().len(), 2);
        assert!(older.get("more").is_none());
    }
}

#[test]
fn resume_includes_active_groups_and_pending_returns_before_the_loaded_turns() {
    let store = history(100);
    store
        .conn
        .execute_batch(
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('child','opencode','OpenCode','ask-first','Review','/tmp',1,2);
             INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
             VALUES ('child',1,'Review','Child answer','done',1,2);
             INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at) VALUES
               ('active','folder','book',3,'a','hash',1), ('past','folder','book',4,'b','hash',2), ('ready','folder','book',5,'c','hash',3);
             UPDATE task_groups SET delivery='ready' WHERE id='ready';
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
             VALUES ('finished','high',0,1,0,'active',0,'one','model','/tmp','read-only','commands','done',1,2,'child',1),
                    ('live','high',0,1,0,'active',1,'two','model','/tmp','read-only','commands','starting',3,NULL,NULL,NULL),
                    ('past','high',0,1,0,'past',0,'one','model','/tmp','read-only','commands','refused',1,2,NULL,NULL),
                    ('ready','high',0,1,0,'ready',0,'one','model','/tmp','read-only','commands','done',1,2,NULL,NULL);",
        )
        .unwrap();
    let mut ask = reader(store);
    let reply = ask(json!({"op":"resume","thread":"book"}));
    assert_eq!(reply["turns"][0]["turn"], 37);
    let earlier = &reply["earlier_tasks"];
    assert_eq!(earlier.as_array().unwrap().len(), 3);
    assert_eq!(earlier[0]["id"], "finished");
    assert_eq!(earlier[1]["id"], "live");
    assert_eq!(earlier[2]["id"], "ready");
    assert_eq!(earlier[2]["return_pending"], true);
    let page = ask(json!({"op":"read-turns","thread":"book","before":37}));
    assert_eq!(page["turns"][2]["tasks"], json!([earlier[0], earlier[1]]));
    assert_eq!(page["turns"][3]["tasks"][0]["id"], "past");
    assert_eq!(page["turns"][4]["tasks"][0], earlier[2]);
    let child = ask(json!({"op":"resume","thread":earlier[0]["child"]["thread"]}));
    assert_eq!(child["parent"]["turn"], 3);
    assert_eq!(child["turns"][0]["answer"], "Child answer");
}

#[test]
fn a_recent_held_group_can_be_recovered_without_loading_every_earlier_turn() {
    let store = history(100);
    for turn in (1..=20).rev() {
        store.conn.execute(
            "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at,delivery,recovery_version)
             VALUES ('group-'||?1,'folder','book',?1,'a','hash',1,'held',1)", [turn]
        ).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
             VALUES ('task-'||?1,'high',0,1,0,'group-'||?1,0,'one','model','/tmp','read-only','commands','interrupted',1,2)",
                [turn],
            )
            .unwrap();
    }
    let mut ask = reader(store);
    let reply = ask(json!({"op":"resume","thread":"book"}));
    let earlier = reply["earlier_tasks"].as_array().unwrap();
    assert_eq!(earlier.len(), 16);
    assert_eq!(earlier.first().unwrap()["turn"], 5);
    assert_eq!(earlier.last().unwrap()["turn"], 20);
    let page = ask(json!({"op":"read-turns","thread":"book","before":37}));
    for (index, item) in earlier.iter().enumerate() {
        assert_eq!(item["recovery"]["state"], "held");
        assert_eq!(&page["turns"][index + 4]["tasks"][0], item);
    }
}
