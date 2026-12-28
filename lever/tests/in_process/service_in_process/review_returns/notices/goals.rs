use super::*;
use serde_json::Value;

fn person(scene: &mut Scene, request: Value) -> Value {
    let reply = scene.svc.handle_request(1, true, false, &request, &mut scene.log).reply;
    reply.unwrap_or_else(|| project_reply(&mut scene.svc, &mut scene.log, 1))
}

fn change(scene: &mut Scene, key: usize, change: Value) -> Value {
    let request = json!({"op":"change-goal","version":1,"thread":"parent","project":"book",
        "key":format!("{key:032x}"),"change":change});
    let reply = person(scene, request);
    assert_eq!(reply["reply"], "goal-changed", "{reply}");
    reply["goal"].clone()
}

fn attached(dir: &TempDir, steers: bool) -> (Scene, Value) {
    attached_tasks(dir, 1, steers)
}

fn attached_tasks(dir: &TempDir, count: usize, steers: bool) -> (Scene, Value) {
    let mut scene = Scene::idle(dir, "each", count, steers);
    let cwd: String = scene
        .db
        .query_row("SELECT cwd FROM threads WHERE id=?1", [&scene.children[0]], |row| {
            row.get(0)
        })
        .unwrap();
    scene
        .db
        .execute("UPDATE threads SET cwd=?1 WHERE id='parent'", [&cwd])
        .unwrap();
    scene.db.execute("UPDATE tasks SET cwd=?1", [&cwd]).unwrap();
    scene
        .db
        .execute(
            "UPDATE task_groups SET folder_id=?1",
            [folder_identity(std::path::Path::new(&cwd))],
        )
        .unwrap();
    scene
        .db
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES ('book','Book');
         INSERT INTO project_folders(project,path,identity,main)
           SELECT 'book',t.cwd,g.folder_id,1 FROM task_groups g JOIN threads t ON t.id=g.parent_thread;
         UPDATE threads SET project_id='book',project_state='chosen',project_choices=NULL WHERE id='parent';
         INSERT INTO project_conversations(project,thread) VALUES ('book','parent');
         UPDATE turns SET from_person=1 WHERE thread_id='parent' AND turn_number=1;
         UPDATE tasks SET access='ask-first',limited_to='parent';",
        )
        .unwrap();
    let goal = change(&mut scene, 1, json!({"kind":"add","turn":1,"text":"Check chapter two"}));
    scene
        .db
        .execute(
            "INSERT INTO goal_turns(thread,turn,goal,revision,assignment)
         SELECT parent_thread,parent_turn,?1,1,NULL FROM task_groups
         UNION ALL SELECT child_thread,child_turn,?1,1,id FROM tasks",
            [goal["goal"].as_str().unwrap()],
        )
        .unwrap();
    scene
        .db
        .execute(
            "INSERT INTO goal_wakes(group_id,instance,mode,model,cwd,copy_id)
             SELECT g.id,p.harness_instance,p.mode,p.model,p.cwd,p.copy_id
             FROM task_groups g JOIN threads p ON p.id=g.parent_thread",
            [],
        )
        .unwrap();
    (scene, goal)
}

#[test]
fn goal_continuation_a_notice_counts_only_running_and_waiting_tasks_of_its_own_goal() {
    for shared in [true, false] {
        let dir = TempDir::new();
        let (mut scene, first) = attached_tasks(&dir, 2, true);
        let owner = if shared {
            first
        } else {
            change(&mut scene, 2, json!({"kind":"add","turn":1,"text":"Compare endings"}))
        };
        scene.ask("Compare chapters");
        scene
            .db
            .execute(
                "INSERT INTO goal_turns(thread,turn,goal,revision) VALUES ('parent',2,?1,1)",
                [owner["goal"].as_str().unwrap()],
            )
            .unwrap();
        scene.db.execute_batch(
            "INSERT INTO task_groups(id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at,folder_id,report)
             SELECT 'next',parent_thread,2,'next','next','collecting',5,folder_id,'each' FROM task_groups WHERE id='group';
             INSERT INTO goal_wakes(group_id,instance,mode,model,cwd,copy_id)
             SELECT 'next',harness_instance,mode,model,cwd,copy_id FROM threads WHERE id='parent';
             UPDATE tasks SET group_id='next' WHERE id='first';
             UPDATE goal_turns SET goal=(SELECT goal FROM goal_turns WHERE thread='parent' AND turn=2)
               WHERE assignment='first';
             INSERT INTO tasks(id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at)
             SELECT 'dependent',effort,0,2,1,group_id,2,instance,model,cwd,access,limited_to,'starting',5
               FROM tasks WHERE id='second';
             INSERT INTO waiting_tasks(task,assignment,allowed) VALUES ('dependent','{}',0);
             INSERT INTO task_prerequisites(task,prerequisite) VALUES ('dependent','second');"
        ).unwrap();
        scene.finish(0);
        let notices = scene.notices();
        let [(_, notice)] = notices.as_slice() else {
            panic!("{notices:?}")
        };
        let expected = if shared {
            "1 other task is still running. 1 task waits to start."
        } else {
            "No other task is running."
        };
        assert!(notice.contains(expected), "{notice}");
        assert_eq!(scene.answer(Answer::Taken).unwrap(), [TASKS[0]]);
    }
}

fn stop(scene: &mut Scene, goal: &Value) {
    let receipt = change(
        scene,
        2,
        json!({"kind":"stop","goal":goal["goal"],"expected_revision":1}),
    );
    assert_eq!(receipt["state"], "stopped");
}

#[test]
fn goal_review_an_ordinary_turn_cannot_take_a_goal_notice_or_consume_its_return() {
    let dir = TempDir::new();
    let (mut scene, goal) = attached(&dir, true);
    scene.ask("My next question");
    scene.finish(0);
    assert!(scene.notices().is_empty(), "{:?}", scene.notices());
    assert_eq!(scene.read(0)["answer"], "ok-1");
    assert_eq!(scene.delivery(), "ready");
    scene.end_turn();
    scene.wait_for_report();
    assert_eq!(scene.reports(), [(3, vec![TASKS[0].to_owned()])]);
    let owner: String = scene
        .db
        .query_row(
            "SELECT goal FROM goal_turns WHERE thread='parent' AND turn=3",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(goal["goal"], owner);
}

#[test]
fn goal_review_a_working_coordinator_hears_its_own_results_across_an_edit() {
    let dir = TempDir::new();
    let (mut scene, goal) = attached(&dir, true);
    scene.ask("My next question");
    let edited = change(
        &mut scene,
        2,
        json!({"kind":"edit","goal":goal["goal"],"expected_revision":1,
        "text":"Check the index too"}),
    );
    scene
        .db
        .execute(
            "INSERT INTO goal_turns(thread,turn,goal,revision) VALUES ('parent',2,?1,2)",
            [edited["goal"].as_str().unwrap()],
        )
        .unwrap();
    scene.finish(0);
    assert_eq!(scene.answer(Answer::Taken).unwrap(), [TASKS[0]]);
    assert_eq!(scene.read(0)["answer"], "ok-1");
    assert_eq!(scene.delivery(), "manual");
    scene.end_turn();
    assert!(scene.reports().is_empty());
}

fn correct(scene: &mut Scene) -> Value {
    let send = json!({"op":"send","thread":scene.children[0],"text":"Only check chapter two"});
    let reply = person(scene, send);
    assert_eq!(reply["reply"], "queued", "{reply}");
    reply
}

fn end_child(scene: &mut Scene, queued: &Value) {
    let child = &scene.children[0];
    scene.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    scene.svc.on_harness_readable(&mut scene.log);
    scene.wake();
    assert_eq!(latest_author(&scene.db, &scene.children[0]).0, 1);
    let state: String = scene
        .db
        .query_row(
            "SELECT state FROM queued WHERE id=?1",
            [queued["queued"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "dropped");
}

#[test]
fn goal_review_a_correction_steers_the_assignment_and_a_late_refusal_cannot_revive_it() {
    let dir = TempDir::new();
    let (mut scene, goal) = attached(&dir, true);
    let correction = correct(&mut scene);
    assert_eq!(correction["state"], "steering", "{correction}");
    let steer = scene
        .handle
        .calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::Steer { steer, thread_id, .. } if thread_id == scene.children[0] => Some(steer),
            _ => None,
        })
        .unwrap();
    stop(&mut scene, &goal);
    scene.handle.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("The turn ended.".into()),
    });
    scene.svc.on_harness_readable(&mut scene.log);
    end_child(&mut scene, &correction);
}

#[test]
fn goal_review_a_queued_correction_cannot_restart_a_stopped_child() {
    let dir = TempDir::new();
    let (mut scene, goal) = attached(&dir, false);
    let correction = correct(&mut scene);
    assert_eq!(correction["state"], "queued", "{correction}");
    stop(&mut scene, &goal);
    end_child(&mut scene, &correction);
}

#[test]
fn goal_review_a_queued_correction_stays_with_the_assignment_when_it_starts() {
    let dir = TempDir::new();
    let (mut scene, goal) = attached(&dir, false);
    assert_eq!(correct(&mut scene)["state"], "queued");
    scene.finish(0);
    wait_for_project_prompt(&mut scene.svc, &scene.handle, &mut scene.log, &scene.children[0], 2);
    assert!(
        !scene
            .handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
    stop(&mut scene, &goal);
    assert!(task_cancellations(&scene.handle).iter().any(|s| s == "s-review"));
}

#[test]
fn goal_review_a_promoted_child_keeps_its_queued_message() {
    let dir = TempDir::new();
    let (mut scene, goal) = attached(&dir, false);
    let correction = correct(&mut scene);
    let promote = json!({"op":"promote","thread":scene.children[0],"task":TASKS[0]});
    let promoted = person(&mut scene, promote);
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    stop(&mut scene, &goal);
    assert!(task_cancellations(&scene.handle).is_empty());
    let state: String = scene
        .db
        .query_row(
            "SELECT state FROM queued WHERE id=?1",
            [correction["queued"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "queued");
    let child = scene.children[0].clone();
    scene.finish(0);
    wait_for_project_prompt(&mut scene.svc, &scene.handle, &mut scene.log, &child, 2);
}
