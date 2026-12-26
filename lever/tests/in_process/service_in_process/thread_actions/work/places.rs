use super::asking::{
    CHILDREN, FULL, ask_before, asks, by_person, fleet, offer_model, receipt, request, serve_fleet, with,
};
use super::copies::{copying, project, repository, thread_in, working};
use super::*;
use std::fs;

const BY_DEFAULT: &str = "This project starts work in copies.";
const OTHER_DELEGATE: &str = "text is also expected to be changed by another delegate here.";
const WAY_OUT: &str = " Nothing was sent. Give workspace as root to share the folder.";
const APART: &str = "Allow in separate copies";
const TOGETHER: &str = "Allow in the project folder";

fn writes(fields: &Value) -> Value {
    let mut writes = with("fake", &json!({"files":["text"]}));
    for (field, value) in fields.as_object().unwrap() {
        writes[field] = value.clone();
    }
    writes
}

fn plain() -> Value {
    with("fake", &json!({}))
}

fn shared() -> Value {
    writes(&json!({"workspace":{"type":"root"}}))
}

fn after(positions: &[u32]) -> Value {
    with("fake", &json!({"after":positions}))
}

fn copy_after(options: &Value) -> Value {
    let mut copy = copying(options);
    copy["after"] = json!([1]);
    copy
}

fn start_in_copies(pair: &Pair) {
    let set = "UPDATE projects SET default_workspace='copy'";
    assert_eq!(pair.db.execute(set, []).unwrap(), 1);
}

fn places(given: &Value) -> Vec<Option<Value>> {
    let tasks = given["tasks"].as_array().unwrap();
    for task in tasks {
        assert!(task.get("refusal").is_none(), "{given}");
        assert_eq!(task["access"], "parent", "{given}");
    }
    tasks
        .iter()
        .map(|task| Some(task.get("copy")?.get("why").cloned().unwrap_or_default()))
        .collect()
}

fn chosen(why: &str) -> Option<Value> {
    Some(json!(why))
}

const ASKED: Option<Value> = Some(Value::Null);

impl Pair {
    fn gives(&mut self, key: &str, members: &[Value]) -> Value {
        let call = tool(self, "main", "delegate", request(key, members));
        receipt(&self.response(&call))
    }

    fn edits(&mut self, thread: &str, file: &str) {
        let path = self.project.join(file);
        fs::write(&path, "edited").unwrap();
        self.harness.push_event(HarnessEvent::FilesEdited {
            thread_id: thread.to_owned(),
            paths: vec![path],
        });
        self.service.on_harness_readable(&mut self.log);
    }

    fn offer(&mut self, thread: &str) -> Value {
        by_person(self, &json!({"op":"delegate-targets","thread":thread}))["copies"].clone()
    }
}

fn answers(card: &Value) -> Vec<(String, String)> {
    let offered = card["answers"].as_array().unwrap().iter();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    offered
        .map(|answer| (text(&answer["answer"]), text(&answer["name"])))
        .collect()
}

fn third(card: &Value) -> Option<String> {
    let offered = answers(card);
    let named = |at: usize| (offered[at].0.as_str(), offered[at].1.as_str());
    assert_eq!(named(0), ("once", "Allow once"));
    assert_eq!(named(offered.len() - 1), ("no", "Decline"));
    match offered.as_slice() {
        [_, _] => None,
        [_, (answer, name), _] => {
            assert_eq!(answer, "elsewhere");
            Some(name.clone())
        }
        _ => panic!("{card}"),
    }
}

#[test]
fn a_delegate_nobody_chose_a_place_for_shares_the_folder_unless_the_project_or_a_named_file_says_otherwise() {
    let twice = vec![chosen(OTHER_DELEGATE); 2];
    for (by_default, members, expected) in [
        (false, vec![plain(), plain(), plain()], vec![None; 3]),
        (
            false,
            vec![writes(&json!({})), with("fake", &json!({"files":["notes"]}))],
            vec![None; 2],
        ),
        (false, vec![writes(&json!({})), writes(&json!({}))], twice),
        (
            false,
            vec![with("fake", &json!({"files":["."]})), writes(&json!({}))],
            vec![
                chosen("This folder is also expected to be changed by another delegate here."),
                chosen(OTHER_DELEGATE),
            ],
        ),
        (
            false,
            vec![shared(), writes(&json!({}))],
            vec![None, chosen(OTHER_DELEGATE)],
        ),
        (false, vec![shared(), shared()], vec![None; 2]),
        (
            false,
            vec![writes(&json!({"workspace":{"type":"copy"}})), writes(&json!({}))],
            vec![ASKED, None],
        ),
        (
            false,
            vec![writes(&json!({})), writes(&json!({"after":[1]}))],
            vec![None; 2],
        ),
        (
            true,
            vec![plain(), shared(), copying(&json!({}))],
            vec![chosen(BY_DEFAULT), None, ASKED],
        ),
        (
            true,
            vec![plain(), after(&[1]), plain()],
            vec![None, None, chosen(BY_DEFAULT)],
        ),
        (true, vec![plain(), after(&[1]), after(&[2])], vec![None; 3]),
        (
            true,
            vec![plain(), with("fake", &json!({"after":[1],"workspace":{"type":"root"}}))],
            vec![None; 2],
        ),
        (true, vec![plain(), copy_after(&json!({}))], vec![None, ASKED]),
        (
            true,
            vec![
                plain(),
                after(&[1]),
                with("fake", &json!({"after":[2],"workspace":{"type":"copy"}})),
            ],
            vec![None, None, ASKED],
        ),
        (
            true,
            vec![plain(), copy_after(&json!({"start":{"revision":"HEAD"}}))],
            vec![chosen(BY_DEFAULT), ASKED],
        ),
    ] {
        let mut pair = self::project(FULL);
        repository(&pair.project);
        if by_default {
            start_in_copies(&pair);
        }
        let given = pair.gives("work", &members);
        assert_eq!(places(&given), expected, "{members:?}");
        let made = |(place, member): (&Option<Value>, &Value)| place.is_some() && member.get("after").is_none();
        let copies = expected.iter().zip(&members).filter(|pair| made(*pair)).count();
        assert_eq!(pair.copies().len(), copies);
        assert_eq!(
            pair.gives("work", &members),
            given,
            "the same key gives the same receipt"
        );
        let thread = pair.caller.clone();
        let rows = by_person(&mut pair, &json!({"op":"tasks","thread":thread}));
        let mut whys: Vec<_> = rows["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["copy"]["why"].clone())
            .collect();
        let mut saved: Vec<_> = expected.into_iter().map(Option::unwrap_or_default).collect();
        whys.sort_by_key(Value::to_string);
        saved.sort_by_key(Value::to_string);
        assert_eq!(whys, saved, "{rows}");
    }
}

#[test]
fn files_of_a_thread_at_work_set_a_delegate_apart_but_never_those_of_its_giver_or_above_it() {
    let mut top = working(self::project(FULL));
    let parent = top.parent.clone();
    top.pair.edits(&parent, "text");
    let (first, _) = top.child_of(&parent, "first", &writes(&json!({"purpose":"The first part"})));
    assert_eq!(top.text("SELECT copy FROM tasks WHERE child_thread=?1", &first), "");
    let below = top.passes_on(&first, "below", &writes(&json!({})));
    assert_eq!(
        places(&receipt(&below)),
        [None],
        "its giver was given the file, and the thread above edited it"
    );

    let beside = top.passes_on(&parent, "beside", &writes(&json!({})));
    let given = receipt(&beside);
    let why = &given["tasks"][0]["copy"]["why"];
    let named = why.as_str().unwrap_or_else(|| panic!("{given}"));
    assert!(named.starts_with("text is also expected to be changed by “"), "{named}");
}

#[test]
fn a_thread_at_work_is_named_only_to_those_who_may_know_of_it() {
    let mut pair = self::project(FULL);
    let stranger = pair.target.clone();
    let outside = pair._dir.0.join("Elsewhere");
    let unrelated = thread_in(&mut pair, &outside, FULL);
    pair.edits(&stranger, "notes");
    pair.edits(&unrelated, "ideas");
    let named = |file: &str| with("fake", &json!({"files":[file]}));
    let given = pair.gives("work", &[named("notes"), named("ideas"), named("text")]);
    let title = "SELECT title FROM threads WHERE id=?1";
    let title: String = pair.db.query_row(title, [&stranger], |row| row.get(0)).unwrap();
    let expected = [
        chosen(&format!("notes is also expected to be changed by “{title}”.")),
        chosen("ideas is also expected to be changed by another thread."),
        None,
    ];
    assert_eq!(places(&given), expected);
}

#[test]
fn a_thread_that_already_works_in_a_copy_keeps_its_delegates_beside_it() {
    let mut top = working(self::project(FULL));
    start_in_copies(&top.pair);
    let parent = top.parent.clone();
    let (first, _) = top.child_of(&parent, "first", &plain());
    let (_, path) = top.copy_of(&first);
    let project = top.pair.project.clone();
    assert_eq!(top.pair.offer(&parent), json!({"available":true}));
    assert_eq!(top.pair.offer(&first), json!({"available":true,"source":project}));

    let shares = receipt(&top.passes_on(&first, "shares", &plain()));
    assert_eq!(places(&shares), [None]);
    let child = shares["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(top.text("SELECT cwd FROM threads WHERE id=?1", child), path);
    let both = top.calls_tool(
        &first,
        "delegate",
        request("both", &[writes(&json!({})), writes(&json!({}))]),
    );
    assert_eq!(places(&receipt(&both)), vec![chosen(OTHER_DELEGATE); 2]);
}

#[test]
fn files_of_work_whose_copies_are_being_made_count_too() {
    let mut top = working(self::project(FULL));
    repository(&top.pair.project);
    let parent = top.parent.clone();
    let (child, _) = top.child_of(&parent, "first", &plain());
    top.turn_to(&parent);
    top.pair.service.hold_copies_for_test(true);
    let copy = with("fake", &json!({"workspace":{"type":"copy"},"files":["notes"]}));
    top.pair.begins(request("held", &[shared(), copy]));
    top.pair.until("a copy begins", |pair| !pair.copies().is_empty());

    top.turn_to(&child);
    let files = json!({"files":["text"]});
    let give = |files: &Value| json!({"op":"delegate","thread":child,"turn":1,"key":files.to_string(),"assignments":[with("fake", files)]});
    let asked = top
        .pair
        .service
        .handle_request(PERSON, true, false, &give(&files), &mut top.pair.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    top.pair.service.hold_copies_for_test(false);
    let given = project_reply(&mut top.pair.service, &mut top.pair.log, PERSON);
    assert_eq!(places(&given), [chosen(OTHER_DELEGATE)], "{given}");
    let notes = by_person(&mut top.pair, &give(&json!({"files":["notes"]})));
    assert_eq!(places(&notes), [None], "{notes}");
}

#[test]
fn each_answer_gives_the_places_it_names_and_the_same_access() {
    let clean = || copying(&json!({"start":{"revision":"HEAD"}}));
    let share = vec![None; 2];
    let apart = vec![ASKED; 2];
    for (members, first, name, moved) in [
        (vec![plain(), plain()], &share, Some(APART), &apart),
        (vec![shared(), shared()], &share, Some(APART), &apart),
        (vec![plain(), clean()], &vec![None, ASKED], Some(APART), &apart),
        (
            vec![copying(&json!({})), copying(&json!({"branch":"draft"}))],
            &apart,
            Some(TOGETHER),
            &share,
        ),
        (
            vec![writes(&json!({})), writes(&json!({}))],
            &vec![chosen(OTHER_DELEGATE); 2],
            Some(TOGETHER),
            &share,
        ),
        (vec![copying(&json!({})), clean()], &apart, None, &share),
    ] {
        for mode in ["ask-first", FULL] {
            for answer in ["once", "elsewhere", "no"] {
                let mut pair = self::project(mode);
                repository(&pair.project);
                if mode == FULL {
                    ask_before(&mut pair);
                }
                let call = tool(&pair, "main", "delegate", request("work", &members));
                let card = asked(&mut pair, &call);
                assert_eq!(third(&card).as_deref(), name, "{members:?}");
                let said = pair.answer(&card, answer);
                if answer == "elsewhere" && name.is_none() {
                    assert_eq!(said["code"], "invalid-answer", "{said}");
                    assert_eq!(pair.answer(&card, "always")["code"], "invalid-answer");
                    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
                    refused(&pair.next(), "declined");
                    assert_eq!((pair.count("tasks"), pair.copies().len()), (0, 0));
                    continue;
                }
                assert_eq!(said["reply"], "ok", "{said}");
                let reply = pair.next();
                if answer == "no" {
                    refused(&reply, "declined");
                    assert_eq!((pair.count("tasks"), pair.copies().len()), (0, 0));
                    continue;
                }
                let given = receipt(&reply);
                let expected = if answer == "once" { first } else { moved };
                assert_eq!(&places(&given), expected, "{members:?} {answer}");
                for task in given["tasks"].as_array().unwrap() {
                    assert_eq!(task["mode"], mode, "{given}");
                    let child = task["child"].as_str().unwrap();
                    let folder: String = pair
                        .db
                        .query_row("SELECT cwd FROM threads WHERE id=?1", [child], |row| row.get(0))
                        .unwrap();
                    let copy = task["copy"]["copy_path"].as_str();
                    assert_eq!(folder, copy.unwrap_or(pair.project.to_str().unwrap()), "{given}");
                }
                assert_eq!(pair.copies().len(), expected.iter().flatten().count());
                assert_eq!(
                    receipt(&pair.response(&call)),
                    given,
                    "a retry asks nobody and gives the same"
                );
            }
        }
    }
}

#[test]
fn the_other_answer_never_takes_a_change_away_from_the_work_that_comes_after_it() {
    let copy_after = || copy_after(&json!({}));
    for (members, name) in [
        (vec![plain(), after(&[1])], None),
        (vec![plain(), copy_after()], None),
        (vec![shared(), after(&[1])], None),
        (vec![shared(), copy_after()], None),
        (vec![plain(), after(&[1]), plain()], None),
        (vec![copying(&json!({})), after(&[1])], Some(APART)),
        (vec![copying(&json!({})), copy_after()], Some(TOGETHER)),
    ] {
        let mut pair = self::project("ask-first");
        let call = tool(&pair, "main", "delegate", request("work", &members));
        let card = asked(&mut pair, &call);
        assert_eq!(third(&card).as_deref(), name, "{members:?}");
        assert_eq!(pair.answer(&card, "no")["reply"], "ok");
        refused(&pair.next(), "declined");
    }
}

#[test]
fn a_change_stays_in_the_folder_for_a_check_that_can_only_read_it_there() {
    let mut check = asks("codex", "commands");
    check["after"] = json!([1]);
    for (by_default, members) in [
        (true, vec![plain(), check.clone()]),
        (false, vec![writes(&json!({})), check.clone(), writes(&json!({}))]),
    ] {
        let mut pair = fleet(HarnessKind::OpenCode, FULL);
        if by_default {
            start_in_copies(&pair);
        }
        let given = pair.gives("work", &members);
        let tasks = given["tasks"].as_array().unwrap();
        let copied: Vec<_> = tasks.iter().map(|task| task.get("copy").is_some()).collect();
        assert_eq!(copied, [false, false, true][..members.len()], "{given}");
        assert_eq!(tasks[1]["access"], "commands", "{given}");

        let mut pair = fleet(HarnessKind::OpenCode, "ask-first");
        let call = tool(&pair, "main", "delegate", request("work", &[plain(), check.clone()]));
        let card = asked(&mut pair, &call);
        assert_eq!(third(&card), None);
    }
}

#[test]
fn a_delegate_of_a_thread_in_a_copy_that_no_thread_owns_gets_its_own_copy_and_the_project() {
    let mut pair = self::project(FULL);
    let caller = pair.caller.clone();
    let owner = "SELECT project_id FROM threads WHERE id=?1";
    let project: String = pair.db.query_row(owner, [&caller], |row| row.get(0)).unwrap();
    let made = by_person(
        &mut pair,
        &json!({"op":"create-project-copy","project":project,"key":"spare"}),
    );
    let folder = made["copy"]["working"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("{made}"))
        .to_owned();
    let thread = thread_in(&mut pair, std::path::Path::new(&folder), FULL);
    let owned: Option<String> = pair.db.query_row(owner, [&thread], |row| row.get(0)).unwrap();
    assert_eq!(owned, None);
    for (key, members, whys) in [
        ("asked", vec![copying(&json!({}))], vec![ASKED]),
        (
            "chosen",
            vec![writes(&json!({})), writes(&json!({}))],
            vec![chosen(OTHER_DELEGATE); 2],
        ),
    ] {
        let give = json!({"op":"delegate","thread":thread,"turn":1,"key":key,"assignments":members});
        let given = by_person(&mut pair, &give);
        assert_eq!(places(&given), whys, "{given}");
        for task in given["tasks"].as_array().unwrap() {
            let child = task["child"].as_str().unwrap();
            let owned: String = pair.db.query_row(owner, [child], |row| row.get(0)).unwrap();
            assert_eq!(owned, project, "{given}");
        }
    }
}

#[test]
fn a_thread_in_a_copy_that_is_a_project_of_its_own_is_neither_offered_nor_given_another_copy() {
    let mut pair = self::project(FULL);
    let caller = pair.caller.clone();
    let owner = "SELECT project_id FROM threads WHERE id=?1";
    let project: String = pair.db.query_row(owner, [&caller], |row| row.get(0)).unwrap();
    let made = by_person(
        &mut pair,
        &json!({"op":"create-project-copy","project":project,"key":"spare"}),
    );
    let folder = made["copy"]["working"]["path"].as_str().unwrap().to_owned();
    let opened = by_person(&mut pair, &json!({"op":"open-project","path":folder}));
    let second = opened["project"].as_str().unwrap_or_else(|| panic!("{opened}"));
    let thread = thread_in(&mut pair, std::path::Path::new(&folder), FULL);
    let owned: String = pair.db.query_row(owner, [&thread], |row| row.get(0)).unwrap();
    assert_eq!(owned, second);
    let before = pair.copies();

    let why = "This thread works in a copy of one project but belongs to another, so Lever can’t give it a further copy. Work in the folder.";
    assert_eq!(pair.offer(&thread), json!({"available":false,"why":why}));
    let give =
        |key: &str, members: Value| json!({"op":"delegate","thread":thread,"turn":1,"key":key,"assignments":members});
    let said = by_person(&mut pair, &give("asked", json!([copying(&json!({}))])));
    assert_eq!(said["message"], why, "{said}");
    let shares = by_person(
        &mut pair,
        &give("chosen", json!([writes(&json!({})), writes(&json!({}))])),
    );
    assert_eq!(places(&shares), [None, None], "{shares}");
    for task in shares["tasks"].as_array().unwrap() {
        let child = task["child"].as_str().unwrap();
        let works_in = "SELECT cwd FROM threads WHERE id=?1";
        let works_in: String = pair.db.query_row(works_in, [child], |row| row.get(0)).unwrap();
        assert_eq!(works_in, folder, "{shares}");
    }
    assert_eq!(pair.copies(), before);
}

#[test]
fn the_other_answer_leaves_readers_and_continued_children_where_they_are() {
    let mut pair = fleet(HarnessKind::OpenCode, "ask-first");
    let reader = asks("codex", "commands");
    let call = tool(
        &pair,
        "main",
        "delegate",
        request("reads", std::slice::from_ref(&reader)),
    );
    let card = asked(&mut pair, &call);
    assert_eq!(third(&card), None);
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    pair.next();
    let call = tool(&pair, "main", "delegate", request("both", &[reader, plain()]));
    let card = asked(&mut pair, &call);
    assert_eq!(third(&card).as_deref(), Some(APART));
    assert_eq!(pair.answer(&card, "elsewhere")["reply"], "ok");
    let given = receipt(&pair.next());
    assert_eq!(given["tasks"][0]["access"], "commands", "{given}");
    assert!(given["tasks"][0].get("copy").is_none(), "{given}");
    assert!(given["tasks"][1]["copy"]["copy_path"].is_string(), "{given}");

    let mut top = working(self::project("ask-first"));
    let call = tool(&top.pair, "main", "delegate", request("first", &[plain()]));
    let card = asked(&mut top.pair, &call);
    assert_eq!(top.pair.answer(&card, "once")["reply"], "ok");
    let given = receipt(&top.pair.next());
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    top.opens(&child, 1, MODEL);
    top.done(&child, 1);
    let again = with("fake", &json!({"continue_child":child}));
    let call = tool(
        &top.pair,
        "main",
        "delegate",
        request("again", std::slice::from_ref(&again)),
    );
    let card = asked(&mut top.pair, &call);
    assert_eq!(third(&card), None);
    assert_eq!(top.pair.answer(&card, "no")["reply"], "ok");
    top.pair.next();
    let call = tool(&top.pair, "main", "delegate", request("with", &[again, plain()]));
    let card = asked(&mut top.pair, &call);
    assert_eq!(third(&card).as_deref(), Some(APART));
    assert_eq!(top.pair.answer(&card, "elsewhere")["reply"], "ok");
    assert_eq!(places(&receipt(&top.pair.next())), [None, ASKED]);
}

#[test]
fn what_begins_while_the_card_shows_changes_no_place() {
    for answer in ["once", "elsewhere"] {
        let mut pair = self::project("ask-first");
        let stranger = pair.target.clone();
        let call = tool(&pair, "main", "delegate", request("work", &[writes(&json!({}))]));
        let card = asked(&mut pair, &call);
        assert_eq!(third(&card).as_deref(), Some(APART));
        pair.edits(&stranger, "text");
        start_in_copies(&pair);
        assert_eq!(pair.answer(&card, answer)["reply"], "ok");
        let expected = if answer == "once" { None } else { ASKED };
        assert_eq!(places(&receipt(&pair.next())), [expected], "{answer}");
    }
}

#[test]
fn an_answer_for_other_places_covers_only_the_access_its_card_showed() {
    let mut top = working(self::project(FULL));
    ask_before(&mut top.pair);
    let call = tool(&top.pair, "main", "delegate", request("work", &[plain()]));
    let card = asked(&mut top.pair, &call);
    let parent = top.parent.clone();
    top.reports(&parent, "main", "ask-first");
    assert_eq!(top.pair.answer(&card, "elsewhere")["reply"], "ok");
    refused(&top.pair.next(), "changed after the person allowed it");
    assert_eq!((top.pair.count("tasks"), top.pair.copies().len()), (0, 0));
}

#[test]
fn copies_are_neither_chosen_nor_offered_where_none_could_be_made() {
    let mut pair = self::project(FULL);
    start_in_copies(&pair);
    let (part, elsewhere) = (pair.project.join("part"), pair._dir.0.join("Elsewhere"));
    let threads = [
        (thread_in(&mut pair, &part, FULL), true),
        (thread_in(&mut pair, &part, "ask-first"), false),
        (thread_in(&mut pair, &elsewhere, FULL), false),
    ];
    let root = pair.project.display().to_string();
    for ((thread, available), why) in threads.iter().zip([
        Value::Null,
        json!(format!(
            "This thread works in {root}/part, and a copy would hold all of {root}. Work in the folder, or give the work from a thread there."
        )),
        json!("This folder is in no project, so Lever can’t keep a copy of it. Work in the folder, or ask the person to add it as a project."),
    ]) {
        let offer = pair.offer(thread);
        assert_eq!((&offer["available"], &offer["why"]), (&json!(available), &why), "{offer}");
        let give = json!({"op":"delegate","thread":thread,"turn":1,"key":"work",
            "assignments":[writes(&json!({})), writes(&json!({}))]});
        let given = by_person(&mut pair, &give);
        assert_eq!(places(&given), [None, None], "{given}");
    }
    assert!(pair.copies().is_empty());
}

#[test]
fn a_card_offers_no_copies_where_none_could_be_made() {
    let mut pair = self::project("ask-first");
    pair.db.execute("UPDATE project_folders SET missing=1", []).unwrap();
    let call = tool(&pair, "main", "delegate", request("work", &[plain()]));
    let card = asked(&mut pair, &call);
    assert_eq!(third(&card), None);
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    assert_eq!(places(&receipt(&pair.next())), [None]);
}

#[test]
fn a_thread_that_can_only_read_is_offered_no_copies() {
    for (mode, offered) in [("plan", false), ("ask-first", true)] {
        let mut pair = self::project(mode);
        let thread = pair.caller.clone();
        assert_eq!(pair.offer(&thread).is_object(), offered, "{mode}");
        let call = tool(&pair, "main", "delegate_targets", json!({}));
        let told = pair.response(&call);
        let told: Value = serde_json::from_str(told["text"].as_str().unwrap()).unwrap();
        assert_eq!(told.get("copies").is_some(), offered, "{told}");
    }
}

#[test]
fn copies_are_offered_only_where_a_listed_target_could_change_files() {
    for (mode, writers) in [
        ("plan", [].as_slice()),
        ("ask-first", ["claude", "fake"].as_slice()),
        (
            FULL,
            ["acp", "antigravity", "claude", "codex", "fake", "opencode"].as_slice(),
        ),
    ] {
        let mut pair = fleet(HarnessKind::ClaudeCode, mode);
        let ids = CHILDREN.iter().map(|(id, ..)| Some(*id));
        for asked in ids.chain([Some("fake"), None]) {
            let mut query = json!({"op":"delegate-targets","thread":pair.caller});
            if let Some(id) = asked {
                query["instance"] = id.into();
            }
            let listed = by_person(&mut pair, &query);
            assert_eq!(listed["reply"], "delegate-targets", "{listed}");
            let offered = asked.map_or(!writers.is_empty(), |id| writers.contains(&id));
            assert_eq!(listed.get("copies").is_some(), offered, "{mode} {asked:?} {listed}");
        }
    }
}

#[test]
fn a_copy_lever_chose_that_cannot_be_made_is_refused_with_the_way_to_share_the_folder() {
    let mut pair = self::project(FULL);
    fs::write(pair._dir.0.join("rules.json"), "{}").unwrap();
    std::os::unix::fs::symlink(pair._dir.0.join("rules.json"), pair.project.join("opencode.json")).unwrap();
    let asked_for = tool(&pair, "main", "delegate", request("asked", &[copying(&json!({}))]));
    let said = pair.response(&asked_for);
    refused(&said, "A copy could not be made. A copy can’t take opencode.json");
    assert!(
        !said["text"].as_str().unwrap().contains("Give workspace as root"),
        "{said}"
    );

    let given = pair.gives("both", &[shared(), writes(&json!({}))]);
    let refusal = given["tasks"][1]["refusal"].as_str().unwrap();
    assert!(refusal.starts_with("A copy could not be made. "), "{refusal}");
    assert!(refusal.ends_with(WAY_OUT), "{refusal}");
    assert!(given["tasks"][0]["child"].is_string(), "{given}");
    assert!(pair.copies().is_empty());
}

#[test]
fn a_harness_whose_settings_lie_where_lever_cannot_see_shares_the_folder_and_no_card_offers_it_a_copy() {
    for hidden in [true, false] {
        let mut pair = Pair::build("ask-first", None, |store, harness, fulcrum, dir, log| {
            let mut service = serve_fleet(
                HarnessKind::ClaudeCode,
                store,
                harness,
                fulcrum.sock.clone(),
                &dir.0,
                log,
            );
            let name = if hidden { "HOME" } else { "API_KEY" };
            let set =
                json!({"op":"set-instance-secret","instance":"claude","name":name,"value":dir.0.join("settings")});
            let set = service.handle_request(PERSON, true, false, &set, log).reply.unwrap();
            assert_eq!(set["reply"], "instance", "{set}");
            catalog::settle_instances(&mut service, log);
            service
        });
        pair.harness.send_models_to_the_asker();
        let (.., model) = CHILDREN.iter().find(|(id, ..)| *id == "claude").unwrap();
        offer_model(&mut pair, "claude", model);
        pair.harness.take_calls();
        let work = with("claude", &json!({}));
        let call = tool(&pair, "main", "delegate", request("card", std::slice::from_ref(&work)));
        let card = asked(&mut pair, &call);
        assert_eq!(third(&card).as_deref(), (!hidden).then_some(APART));
        assert_eq!(pair.answer(&card, "no")["reply"], "ok");
        pair.next();
        start_in_copies(&pair);
        let call = tool(&pair, "main", "delegate", request("work", &[work]));
        let card = asked(&mut pair, &call);
        assert_eq!(third(&card).as_deref(), (!hidden).then_some(TOGETHER));
        assert_eq!(pair.answer(&card, "once")["reply"], "ok");
        let expected = if hidden { None } else { chosen(BY_DEFAULT) };
        assert_eq!(places(&receipt(&pair.next())), [expected]);
    }
}

#[test]
fn the_other_answer_names_the_copy_that_a_thread_shares_and_not_the_project() {
    let mut top = working(self::project("ask-first"));
    let parent = top.parent.clone();
    let call = tool(&top.pair, "main", "delegate", request("first", &[copying(&json!({}))]));
    let card = asked(&mut top.pair, &call);
    assert_eq!(top.pair.answer(&card, "once")["reply"], "ok");
    let given = receipt(&top.pair.next());
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    top.opens(&child, 1, MODEL);
    let (_, path) = top.copy_of(&child);
    top.turn_to(&child);
    let call = tool(&top.pair, &child, "delegate", request("below", &[copying(&json!({}))]));
    let card = asked(&mut top.pair, &call);
    assert_eq!(third(&card).as_deref(), Some("Allow in the shared copy"));
    top.pair.caller.clone_from(&child);
    assert_eq!(top.pair.answer(&card, "elsewhere")["reply"], "ok");
    let given = receipt(&top.pair.next());
    assert_eq!(places(&given), [None]);
    let below = given["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(top.text("SELECT cwd FROM threads WHERE id=?1", below), path);
    assert_ne!(parent, child);
}
