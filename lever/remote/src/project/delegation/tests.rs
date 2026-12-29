// SPDX-License-Identifier: MIT

use super::*;
use serde_json::{Value, from_value, json, to_string};

const KEY: &str = "5e884898da28047151d0e56f8dc6292773603d0d6aabbd3a4e2bdbb3f7d2c9a1";

fn summary(extra: Value) -> local::TaskSummary {
    let mut task = json!({
        "id":"d","group":"g","turn":4,"position":1,"state":"working","instance":"h","model":"m","access":"parent","started":5
    });
    let extra = extra.as_object().unwrap().clone();
    task.as_object_mut().unwrap().extend(extra);
    from_value(task).unwrap()
}

#[test]
fn work_on_a_paired_machine_shows_its_name_and_never_a_local_thread_or_a_key() {
    let child = json!({"thread":"remote","turn":1});
    let row = task(&summary(json!({"child":child,"fleet":{
        "direction":"outgoing","machine":{"id":KEY,"name":"Workshop"},"thread":"far","state":"local-decision","child":child
    }})));
    assert_eq!(row.child, None);
    let paired = row.paired.as_ref().unwrap();
    assert_eq!(paired.machine, "Workshop");
    assert_eq!(paired.state.as_deref(), Some("Answer on that machine"));
    let text = to_string(&row).unwrap();
    assert!(!text.contains(KEY) && !text.contains("far") && !text.contains("remote"));

    let row = task(&summary(json!({"child":{"thread":"here","turn":1},"fleet":{
        "direction":"incoming","machine":{"id":KEY,"name":"Workshop"},"parent":"p","turn":1,"group":"g","task":"d","position":0
    }})));
    assert_eq!(row.child.unwrap().thread, "here");
    assert_eq!(row.paired.unwrap().state, None);
}

#[test]
fn a_task_leaves_out_its_copy_and_says_why_it_has_not_started() {
    let row = task(&summary(json!({
        "state":"starting","copy":{"cwd":"/private/copy","copy":"c"},
        "after":[{"task":"b","position":0,"purpose":"Check the API","state":"working"}]
    })));
    assert_eq!(row.start_status.as_deref(), Some("Waits for “Check the API”"));
    assert!(!to_string(&row).unwrap().contains("/private"));
    for (state, status) in [
        (
            "waiting",
            Some("Trying again, attempt 2 of 3. The harness stopped before it was ready. No prompt was sent."),
        ),
        ("started", None),
    ] {
        let retry = json!({"attempt":2,"limit":3,"reason":"exited","state":state});
        let row = task(&summary(json!({"state":"starting","retry":retry})));
        assert_eq!(row.start_status.as_deref(), status);
    }
    let retry = json!({"attempt":2,"limit":3,"reason":"exited","state":"waiting"});
    let stopped = task(&summary(json!({"state":"starting","retry":retry,"group_stopped":true})));
    assert_eq!(stopped.start_status, None);
    let row = task(&summary(json!({"state":"later"})));
    assert_eq!(row.state, wire::TaskState::Interrupted);
    assert_eq!(row.start_status, None);
}

#[test]
fn evidence_leaves_out_the_folder_it_compared() {
    let turn = |turn: u64, source: Value| json!({"turn":turn,"answer_bytes":3,"source":source});
    let record: local::DelegateEvidence = from_value(json!({
        "task":"d","outcome":"done","folder":"/private/project","checked":9,"revision":"abc",
        "assigned":turn(1, json!({"observed":8,"access":"parent","folder_changed":true})),
        "latest":turn(2, Value::Null)
    }))
    .unwrap();
    let found = evidence(&record);
    assert_eq!(found.assigned.folder_changed, Some(true));
    assert_eq!(found.latest.unwrap().folder_changed, None);
    assert!(!to_string(&found).unwrap().contains("private"));
}

#[test]
fn ending_a_harness_jobs_wait_says_that_it_ends_them_all() {
    for (on, all) in [("session", true), ("time", false)] {
        let record = from_value(json!({"wait":"w","thread":"t","on":on,"what":"Jobs"})).unwrap();
        assert_eq!(wait(&record).ends_session_jobs, all);
    }
}
