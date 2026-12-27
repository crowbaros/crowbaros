use super::asking::{FULL, by_person, receipt, request, with};
use super::copies::{project, repository, working};
use super::*;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

fn alternatives(key: &str) -> Value {
    let work = ["Brief", "Detailed", "Illustrated"].map(|name| {
        with(
            "fake",
            &json!({"purpose":name,"brief":format!("Write a {name} ending."),"files":["text"]}),
        )
    });
    let mut group = request(key, &work);
    group["alternatives"] = json!(true);
    group["report"] = json!("group");
    group
}

fn start(git: bool) -> (Working, Value) {
    let mut pair = project(FULL);
    if git {
        repository(&pair.project);
        fs::write(pair.project.join("draft"), "untracked").unwrap();
    }
    let group = alternatives("endings");
    let call = tool(&pair, "main", "delegate", group);
    let given = receipt(&pair.response(&call));
    let mut work = working(pair);
    let mut folders = BTreeSet::new();
    let mut bases = BTreeSet::new();
    for member in given["tasks"].as_array().unwrap() {
        let copy = &member["copy"];
        let path = Path::new(copy["copy_path"].as_str().unwrap());
        let child = member["child"].as_str().unwrap();
        assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
        if git {
            assert_eq!(fs::read(path.join("draft")).unwrap(), b"untracked");
            assert!(copy["alternative"]["start_revision"].is_string(), "{copy}");
        }
        folders.insert(copy["alternative"]["working_identity"].as_str().unwrap());
        bases.insert(copy["alternative"]["basis"].as_str().unwrap());
        let prompt = work.opens(child, 1, MODEL);
        assert!(prompt.contains("your own copy"), "{prompt}");
        assert_eq!(work.opened_in(child, 1), [path.to_str().unwrap()]);
    }
    assert_eq!((folders.len(), bases.len()), (3, 1));
    (work, given)
}

fn inspect(work: &mut Working, group: &Value) -> Value {
    let query = json!({"op":"versions","thread":work.parent,"group":group["group"]});
    let result = by_person(&mut work.pair, &query);
    assert_eq!(result["reply"], "versions", "{result}");
    assert_eq!(result["versions"].as_array().unwrap().len(), 3);
    result
}

fn decision(review: &Value, positions: &[usize]) -> Value {
    let selected: Vec<_> = positions.iter().map(|&i| &review["versions"][i]["task"]).collect();
    json!({"op":"versions","thread":review["thread"],"group":review["group"],"review":review["review"],"selected":selected})
}

fn confirm(work: &mut Working, review: &Value) -> Value {
    let request = json!({"op":"remove-copies","confirmation":review["confirmation"]});
    by_person(&mut work.pair, &request)
}

#[test]
fn three_alternatives_keep_their_own_edits_and_the_reviewed_choice_through_restart_and_discard() {
    let (mut work, group) = start(false);
    let member = |i: usize| &group["tasks"][i];
    let path = |i: usize| Path::new(member(i)["copy"]["copy_path"].as_str().unwrap()).join("text");
    let child = |i: usize| member(i)["child"].as_str().unwrap();
    for (i, text) in ["short", "long", "rough"].into_iter().enumerate() {
        fs::write(path(i), text).unwrap();
        if i != 2 {
            work.done(child(i), 1);
        }
    }
    let running = inspect(&mut work, &group);
    assert!(running["versions"][2]["blocked"].is_string(), "{running}");
    work.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: child(2).into(),
        turn: 1,
        outcome: TurnOutcome::Failed(crowbar_lever::harness::Failure::new("Offline", None)),
    });
    work.rows_until(|w| w.task_of(child(2)) == "failed");
    let first = inspect(&mut work, &group);
    assert_eq!(first["versions"][2]["assigned"], "failed", "{first}");
    assert!(first["versions"][2]["blocked"].is_string(), "{first}");
    assert_eq!(by_person(&mut work.pair, &decision(&first, &[0, 2]))["reply"], "error");
    assert_eq!(inspect(&mut work, &group), first);
    let revise = json!({"op":"send","thread":child(1),"text":"Keep the final sentence."});
    let sent = person(&mut work.pair, &revise);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(
        work.prompt_in(child(1), 2)
            .unwrap()
            .contains("Keep the final sentence.")
    );
    fs::write(path(1), "revised").unwrap();
    work.finishes(child(1), 2);
    let stale = by_person(&mut work.pair, &decision(&first, &[1]));
    assert_eq!(stale["reply"], "error", "{stale}");
    let revised = inspect(&mut work, &group);
    let row = &revised["versions"][1];
    assert_eq!(row["child"]["turn"], 1);
    assert_eq!(row["latest"]["turn"], 2);
    assert_eq!(row["latest"]["outcome"], "done");
    assert!(row["latest"]["excerpt"].as_str().unwrap().contains("Answer 2"));
    assert_ne!(row["revision"], first["versions"][1]["revision"]);
    assert_eq!(
        row["alternative"]["basis"],
        first["versions"][1]["alternative"]["basis"]
    );
    let chosen = by_person(&mut work.pair, &decision(&revised, &[1]));
    assert_eq!(chosen["reply"], "versions", "{chosen}");
    let choice = &chosen["versions"][1]["alternative"]["chosen"];
    assert_eq!(choice["turn"], 2, "{chosen}");
    assert_eq!(choice["revision"], row["revision"]);
    assert_eq!(by_person(&mut work.pair, &decision(&revised, &[]))["reply"], "error");
    let before = work.pair.copies();
    let mut work = work.restart();
    assert_eq!(inspect(&mut work, &group), chosen);
    assert_eq!(work.pair.copies(), before);
    assert_eq!(fs::read(path(0)).unwrap(), b"short");
    assert_eq!(fs::read(path(1)).unwrap(), b"revised");
    assert_eq!(fs::read(path(2)).unwrap(), b"rough");
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
    let remove = json!({"op":"review-copies","type":"task","task":member(2)["task"]});
    let review = by_person(&mut work.pair, &remove);
    assert_eq!(review["discard"], false, "{review}");
    let unique = confirm(&mut work, &review);
    assert_eq!(unique["discard"], true, "{unique}");
    assert!(unique["copies"][0]["work"].to_string().contains("text"));
    assert_eq!(fs::read(path(2)).unwrap(), b"rough");
    let removed = confirm(&mut work, &unique);
    assert_eq!(removed["reply"], "copies-removed", "{removed}");
    assert!(!path(2).exists());
    let after = inspect(&mut work, &group);
    assert_eq!(after["versions"][2]["assigned"], "failed");
    assert_eq!(after["versions"][2]["copy"]["copy_removed"], true);
    assert_eq!(after["versions"][1]["alternative"]["chosen"], *choice);
    assert_eq!(fs::read(path(0)).unwrap(), b"short");
    assert_eq!(fs::read(path(1)).unwrap(), b"revised");
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
}
