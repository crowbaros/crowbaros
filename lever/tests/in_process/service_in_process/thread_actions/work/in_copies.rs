use super::asking::{FULL, by_person, receipt, request, with};
use super::copies::{copying, project, repository, thread_in, working};
use super::*;
use std::fs;

const SHARED: &str = "may be changing the same folder";
const HERE: &str = "Name the files you changed and say that they are in this copy.";
const BRING_OVER: &str = "Bring over only what the request covers.";
const COMMANDS: [&str; 3] = ["read-tree lever-start", "add -A", "diff --cached lever-start"];

#[test]
fn a_delegate_in_a_copy_is_told_so_and_not_of_a_shared_folder() {
    for git in [false, true] {
        let mut working = working(project(FULL));
        let folder = working.pair.project.display().to_string();
        let commit = git.then(|| repository(&working.pair.project));
        fs::write(working.pair.project.join(".env"), "secret").unwrap();
        let parent = working.parent.clone();
        let own = commit
            .as_ref()
            .map_or_else(|| json!({}), |commit| json!({"compare_with":commit}));
        let (child, brief) = working.child_of(&parent, "first", &copying(&own));
        assert!(
            !brief.contains(SHARED) && !brief.contains("leave the project alone"),
            "{brief}"
        );
        for part in [
            format!("This session’s folder is your own copy of \"{folder}\", made from its current files"),
            format!("Leave \"{folder}\" as it is"),
            "The copy doesn’t have 1 item with a sensitive name (.env).".into(),
            "the first build takes longer".into(),
            HERE.into(),
        ] {
            assert!(brief.contains(&part), "{part}: {brief}");
        }
        for command in COMMANDS {
            assert_eq!(brief.contains(&format!("git {command}")), git, "{brief}");
        }
        if let Some(commit) = commit {
            assert!(brief.contains(&format!("since commit {}.", &commit[..12])), "{brief}");
            let branch = working.text("SELECT copy->>'$.copy_branch' FROM tasks WHERE child_thread=?1", &child);
            assert!(brief.contains(&format!("Stay on its branch, \"{branch}\".")), "{brief}");
        }
        let (below, brief) = working.child_of(&child, "shares", &with("fake", &json!({})));
        assert!(brief.contains(SHARED) && !brief.contains("your own copy"), "{brief}");
        working.done(&below, 1);
        working.finishes(&child, 1);
        assert!(working.prompt_in(&child, 2).is_some());
        working.done(&child, 2);
        let again = request("again", &[with("fake", &json!({"continue_child":child}))]);
        receipt(&working.calls_tool(&parent, "delegate", again));
        let brief = working.opens(&child, 3, MODEL);
        assert!(
            brief.contains("your own copy") && !brief.contains("first build"),
            "{brief}"
        );
    }
}

#[test]
fn a_delegate_in_a_copy_is_told_of_the_projects_setup_which_lever_did_not_run() {
    let mut working = working(project(FULL));
    let parent = working.parent.clone();
    let id = working.text("SELECT project_id FROM threads WHERE id=?1", &parent);
    let scripts = json!([
        {"id":"install","name":"Install","command":"touch installed","run_on_copy_create":true},
        {"id":"check","name":"Check","command":"touch checked"},
    ]);
    let set = "UPDATE projects SET scripts=?2 WHERE id=?1";
    assert_eq!(working.pair.db.execute(set, (&id, scripts.to_string())).unwrap(), 1);
    let (child, brief) = working.child_of(&parent, "first", &copying(&json!({})));
    assert!(
        brief.contains(r#"[{"name":"Install","command":"touch installed"}]"#),
        "{brief}"
    );
    assert!(!brief.contains("touch checked"), "{brief}");
    let (_, copy) = working.copy_of(&child);
    assert!(!fs::exists(format!("{copy}/installed")).unwrap());
}

#[test]
fn a_parent_is_told_what_to_do_with_work_in_a_copy_and_nothing_of_it_otherwise() {
    for (in_a_copy, reads) in [(false, false), (true, false), (true, true)] {
        let mut working = working(project(FULL));
        let parent = working.parent.clone();
        let fields = if in_a_copy {
            copying(&json!({}))
        } else {
            with("fake", &json!({}))
        };
        let (child, _) = working.child_of(&parent, "first", &fields);
        working.child.clone_from(&child);
        let open = working.result();
        assert!(!open.to_string().contains(BRING_OVER), "{open}");
        working.done(&child, 1);
        if reads {
            let result = working.result();
            let note = result["note"].as_str().unwrap();
            assert!(
                note.starts_with("A task with copy worked in its own copy") && note.contains(BRING_OVER),
                "{note}"
            );
            continue;
        }
        if !in_a_copy {
            assert_eq!(working.result().get("note"), None);
            continue;
        }
        working.end(&parent, 1);
        let report = working.prompt_in(&parent, 2).unwrap();
        let (told, results) = report.split_once("\n[").unwrap();
        assert!(told.contains(BRING_OVER), "{report}");
        for command in COMMANDS {
            assert!(told.contains(&format!("git -C COPY {command}")), "{report}");
        }
        assert!(!told.contains("It holds all of"), "{report}");
        assert!(results.contains(&working.copy_of(&child).1), "{report}");
    }
}

#[test]
fn a_parent_below_the_root_and_its_delegate_are_told_where_names_start() {
    let mut pair = project(FULL);
    let root = pair.project.display().to_string();
    let part = pair.project.join("part");
    fs::create_dir(&part).unwrap();
    fs::write(part.join("page"), "one").unwrap();
    let parent = thread_in(&mut pair, &part, FULL);
    let given = by_person(
        &mut pair,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"one","assignments":[with("fake", &json!({"files":["page"],"workspace":{"type":"copy"}}))]}),
    );
    let child = given["tasks"][0]["child"]
        .as_str()
        .unwrap_or_else(|| panic!("{given}"))
        .to_owned();
    let mut working = working(pair);
    let brief = working.opens(&child, 1, MODEL);
    assert!(
        brief.contains("The parent works in \"part\" of it, and paths in the brief start there."),
        "{brief}"
    );
    assert!(brief.contains(r#"expects you to change ["part/page"]"#), "{brief}");
    working.done(&child, 1);
    working.finishes(&parent, 1);
    let report = working.prompt_in(&parent, 2).unwrap();
    assert!(
        report.contains(&format!("It holds all of \"{root}\", so names in files")),
        "{report}"
    );
}
