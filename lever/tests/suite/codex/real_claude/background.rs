use super::*;
use std::collections::HashSet;

const WAIT_FOR_DRAFT: &str =
    "for i in {1..250}; do if test -f draft-ready; then cat draft.txt; exit; fi; sleep 0.1; done; exit 1";

fn review_on_report(launch: Value) {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let parallel = launch.get("parallel").is_some();
    let helper_checks_targets = launch["name"] == "Agent" && !parallel;
    let review =
        |brief: &str| json!({"instance":"real","model":"sonnet","effort":"high","brief":brief,"access":"parent"});
    let calls = json!([
        launch,
        {"name":"ToolSearch","arguments":{
            "query":"select:mcp__crowbar__delegate_targets,mcp__crowbar__delegate,mcp__crowbar__task_result"}},
        {"name":"mcp__crowbar__delegate_targets","arguments":{"instance":"real"}},
        {"name":"mcp__crowbar__delegate","arguments":{"key":"reviews","report":"group",
            "assignments":[review("Review the heading."),review("Review the ending.")]}}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    person.set_read_timeout(Some(PATIENCE)).unwrap();
    let model = ready(&mut person, &work);
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":work,"instance":"real","model":model,
        "mode":"full-access","text":"Review when the background work reports."}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    let first = turn_events(&mut person, parent, 1);
    assert_eq!(text_of(&first), "Waiting for the draft.", "{first:?}");
    fs::write(work.join("draft-ready"), "").unwrap();
    let mut done = HashSet::new();
    let mut answer = String::new();
    let end = read_until(&mut person, |event| {
        if event["thread"] != parent {
            return false;
        }
        if event["event"] == "task" && event["task"]["ended"].is_number() {
            assert_eq!(event["task"]["state"], "done", "{event}");
            done.insert(event["task"]["id"].as_str().unwrap().to_owned());
            if done.len() == 2 {
                fs::write(work.join("reviews-ready"), "").unwrap();
            }
        }
        if event["event"] == "text" {
            answer.push_str(event["text"].as_str().unwrap());
        }
        if parallel
            && event["turn"] == 2
            && event["event"] == "done"
            && matches!(answer.as_str(), "" | "Waiting for the other draft.")
        {
            answer.clear();
            return false;
        }
        matches!(event["event"].as_str(), Some("done" | "failed" | "stopped"))
    });
    let record = resume(&mut person, parent);
    let turn = end["turn"].as_u64().unwrap() as usize;
    let reports = &record["turns"].as_array().unwrap()[1..turn];
    assert!(
        !reports.is_empty() && reports.iter().all(|r| r["origin"] == "harness" && r["state"] == "done"),
        "{reports:?}"
    );
    let report = reports.last().unwrap();
    let text = report["answer"].as_str().unwrap();
    let replies: Vec<String> = serde_json::from_str(text).unwrap_or_else(|_| panic!("{reports:?}"));
    let replies = replies
        .iter()
        .map(|s| serde_json::from_str::<Value>(s).unwrap_or_else(|_| panic!("{s}")))
        .collect::<Vec<_>>();
    assert_eq!(replies[0]["reply"], "delegate-targets", "{replies:?}");
    assert_eq!(replies[1]["reply"], "delegated");
    assert_eq!(replies[1]["turn"], turn);
    assert_eq!(done.len(), 2);
    if helper_checks_targets {
        let refused = fs::read_to_string(dir.0.join("helper-answer")).unwrap();
        assert!(
            refused.contains("Only the main session") || refused.contains("No such tool"),
            "{refused}"
        );
    }
    for (i, answer) in ["The heading is clear.", "The ending is clear."].iter().enumerate() {
        let member = &replies[1]["tasks"][i];
        assert!(done.contains(member["task"].as_str().unwrap()));
        assert_eq!(replies[i + 2]["child"]["thread"], member["child"]);
        assert_eq!(replies[i + 2]["answer"], *answer, "{replies:?}");
    }
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_reviews_on_a_background_command_report() {
    review_on_report(json!({"name":"Bash","arguments":{"description":"Wait for the draft",
        "command":WAIT_FOR_DRAFT,"run_in_background":true}}));
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_reviews_after_moving_a_long_command_to_the_background() {
    review_on_report(json!({"name":"Bash","arguments":{"description":"Wait for the draft",
        "command":WAIT_FOR_DRAFT,"timeout":4000}}));
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_reviews_on_a_background_subagent_report() {
    review_on_report(json!({"name":"Agent","arguments":{"description":"Check the draft",
        "prompt":"Check the draft in the background.","subagent_type":"general-purpose","run_in_background":true}}));
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_reviews_after_both_background_subagents_report() {
    let agent = |part: &str| {
        json!({"name":"Agent","arguments":{"description":format!("Check the {part}"),
        "prompt":"Check the draft in the background.","subagent_type":"general-purpose"}})
    };
    let mut first = agent("heading");
    first["parallel"] = agent("ending");
    review_on_report(first);
}
