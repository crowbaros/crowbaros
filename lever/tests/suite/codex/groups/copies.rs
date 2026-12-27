use super::recovery::claude::delegate_instance;
use super::*;
use crate::claude_code::{wait_for_instance_state, write_stub_account};
use crate::codex::opencode;
use crate::common::{ask_lever, link_fixture, wait_until, write_script};
use crate::projects::copies::{git, repo};
use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

const EDITS: &str = "printf \"$PWD\" > text; echo new > added; rm remove; pwd";
const SHOWS: &str = "(export GIT_INDEX_FILE=.git/lever-changes && git read-tree lever-start $(git rev-parse -q --verify HEAD) && { git add -A --ignore-errors; git diff --cached --name-status --no-renames lever-start; })";

pub(in crate::codex) fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(at) = folders.pop() {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.strip_prefix(root).unwrap().to_owned(), fs::read(&path).unwrap());
            }
        }
    }
    found
}

pub(in crate::codex) fn at_work(
    dir: &Path,
    instances: Vec<Value>,
    folder: &Path,
) -> (RunningLever, UnixStream, String) {
    let (lever, mut peer, parent) = delegate_parent_in(dir, instances, folder);
    let opened = ask_lever(&mut peer, json!({"op":"open-project","path":folder}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    wait_until("the parent's project", || {
        let list = call(&mut peer, json!({"op":"list"}));
        list["threads"][0]["project"] == opened["project"]
    });
    (lever, peer, parent)
}

pub(in crate::codex) fn assignment(instance: &str, model: &str, brief: &str, workspace: &Value) -> Value {
    json!({"instance":instance,"model":model,"effort":"high","brief":brief,"workspace":workspace})
}

pub(in crate::codex) fn in_copies(key: &str, assignments: &[Value]) -> Value {
    json!({"name":"delegate","arguments":{"key":key,"report":"group","assignments":assignments}})
}

pub(in crate::codex) fn changed(copy: &Path) -> Vec<String> {
    let shown = Command::new("sh")
        .args(["-c", SHOWS])
        .current_dir(copy)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&shown.stderr);
    assert!(shown.status.success() && said.is_empty(), "{said}");
    let diff = String::from_utf8(shown.stdout).unwrap();
    diff.lines().map(|line| line.replace('\t', " ")).collect()
}

#[test]
fn delegates_on_three_harnesses_change_the_same_file_each_in_its_own_copy() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let first = repo(&book);
    fs::write(book.join("staged"), "staged").unwrap();
    git(&book, &["add", "staged"]);
    git(&book, &["commit", "-q", "-m", "second"]);
    fs::write(book.join("staged"), "staged again").unwrap();
    git(&book, &["add", "staged"]);
    fs::write(book.join("text"), "edited").unwrap();
    fs::write(book.join("idea"), "untracked").unwrap();

    write_stub_account(&dir.0.join("account"), "person@example.org");
    link_fixture(&dir.0, "fixture-opencode", "codex/opencode_stub.py");
    fs::write(dir.0.join("case"), "shell").unwrap();
    let instances = vec![delegate_instance(&dir.0), opencode::instance(&dir.0)];
    write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{"contains":"Run here: ","steps":[{"step":"shell","run":EDITS}]}]}),
    );
    let (_lever, mut peer, parent) = at_work(&dir.0, instances, &book);
    wait_for_instance_state(&mut peer, "checker", "signed-in");
    opencode::wait_for_version(&dir.0, &mut peer);
    for instance in ["fixture", "checker", "work"] {
        let models = call(&mut peer, json!({"op":"models","instance":instance,"cwd":book}));
        assert_eq!(models["reply"], "models", "{models}");
    }
    let model = "opencode/example-free";
    call(
        &mut peer,
        json!({"op":"efforts","instance":"work","model":model,"cwd":book}),
    );

    let brief = format!("Run here: {EDITS}");
    let own = json!({"type":"copy","compare_with":first});
    let before = files(&book);
    let three = [("fixture", "fixture"), ("checker", "sonnet"), ("work", model)];
    let three = three.map(|(instance, model)| assignment(instance, model, &brief, &own));
    let n = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("three", &three)]));
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    let results = report(&mut peer, &parent, n);
    assert_eq!(files(&book), before);
    for (task, result) in receipt["tasks"].as_array().unwrap().iter().zip(&results) {
        let instance = &result["instance"];
        let path = Path::new(
            task["copy"]["copy_path"]
                .as_str()
                .unwrap_or_else(|| panic!("{receipt}")),
        );
        assert_eq!(task["copy"]["copy_source"], json!(book));
        assert_eq!(result["state"], "done", "{results:?}");
        assert_eq!(
            result["answer"].as_str().unwrap().trim(),
            path.to_str().unwrap(),
            "{instance}"
        );
        assert_eq!(result["copy"]["copy_path"], task["copy"]["copy_path"], "{instance}");
        let now = files(path);
        assert_eq!(now[Path::new("text")], path.to_str().unwrap().as_bytes(), "{instance}");
        assert_eq!(now[Path::new("staged")], b"staged again", "{instance}");
        assert_eq!(now[Path::new("idea")], b"untracked", "{instance}");
        assert_eq!(changed(path), ["A added", "D remove", "M text"], "{instance}");
        let given = git(path, &["diff", "--name-status", "lever-base", "lever-start"]);
        assert_eq!(given.replace('\t', " "), "A idea\nA staged\nM text", "{instance}");
    }
}

#[test]
fn a_repair_passes_its_check_in_the_copy_and_a_copy_that_cannot_be_made_gets_no_brief() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    fs::write(
        book.join("check"),
        "grep -q repaired text && echo passed || echo failed",
    )
    .unwrap();
    let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let before = files(&book);
    let missing = json!({"type":"copy","compare_with":"0".repeat(40)});
    let members = [
        assignment(
            "fixture",
            "fixture",
            "Run here: echo repaired > text; sh check",
            &json!({"type":"copy"}),
        ),
        assignment("fixture", "fixture", "Run here: echo lost > text", &missing),
        assignment("fixture", "fixture", "Run here: sh check", &json!({"type":"root"})),
    ];
    let n = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("repair", &members)]));
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    let refusal = receipt["tasks"][1]["refusal"]
        .as_str()
        .unwrap_or_else(|| panic!("{receipt}"));
    assert!(
        refusal.starts_with("A copy could not be made. Commit 0000000"),
        "{refusal}"
    );
    assert!(receipt["tasks"][2].get("copy").is_none(), "{receipt}");
    let results = report(&mut peer, &parent, n);
    let answers: Vec<_> = results
        .iter()
        .map(|result| result["answer"].as_str().unwrap_or("none"))
        .collect();
    assert_eq!(answers, ["passed\n", "none", "failed\n"], "{results:?}");
    let mut briefs: Vec<_> = fs::read_to_string(dir.0.join("briefs"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    briefs.sort();
    assert_eq!(
        briefs,
        ["Run here: echo repaired > text; sh check", "Run here: sh check"]
    );
    assert_eq!(files(&book), before);
}

#[test]
fn a_delegates_copy_starts_from_the_point_that_was_asked_for() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let first = repo(&book);
    git(&book, &["branch", "other"]);
    git(&book, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        &book,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
    );
    fs::write(book.join("text"), "committed").unwrap();
    git(&book, &["commit", "-q", "-am", "second"]);
    fs::write(book.join("text"), "current").unwrap();
    fs::write(book.join("idea"), "untracked").unwrap();
    let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    let plain = dir.0.join("Notes");
    fs::create_dir(&plain).unwrap();
    fs::write(plain.join("text"), "plain").unwrap();
    let opened = ask_lever(&mut peer, json!({"op":"open-project","path":plain}));
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":plain,"instance":"fixture","project":opened["project"],"text":"Private parent question"}),
    );
    let notes = sent["thread"].as_str().unwrap().to_owned();
    turn_events(&mut peer, &notes, 1);
    for (parent, folder, starts) in [
        (
            &parent,
            &book,
            vec![
                (json!({"type":"copy"}), "current", true),
                (json!({"type":"copy","base_ref":"HEAD"}), "committed", false),
                (json!({"type":"copy","base_ref":"other"}), "original", false),
            ],
        ),
        (
            &parent,
            &book,
            vec![
                (json!({"type":"copy","start":{"revision":first}}), "original", false),
                (json!({"type":"copy","start_from_origin":true}), "original", false),
            ],
        ),
        (&notes, &plain, vec![(json!({"type":"copy"}), "plain", false)]),
    ] {
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":folder}));
        let members: Vec<_> = starts
            .iter()
            .map(|(workspace, ..)| {
                assignment(
                    "fixture",
                    "fixture",
                    "Run here: cat text; echo; ls idea 2>&1 | head -1",
                    workspace,
                )
            })
            .collect();
        let n = send_calls(&dir.0, &mut peer, parent, json!([in_copies("starts", &members)]));
        let receipt = tool_results(&mut peer, parent, n)["replies"][0].clone();
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        for (result, (workspace, text, idea)) in report(&mut peer, parent, n).iter().zip(&starts) {
            let answer = result["answer"].as_str().unwrap_or_else(|| panic!("{result}"));
            assert_eq!(answer.lines().next(), Some(*text), "{workspace}");
            assert_eq!(
                answer.lines().any(|line| line == "idea"),
                *idea,
                "{workspace}: {answer}"
            );
        }
    }
}

#[test]
fn a_task_that_waited_works_in_a_copy_of_the_project_as_the_earlier_task_left_it() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let first = assignment(
        "fixture",
        "fixture",
        "Run here: echo first > text; echo new > idea",
        &json!({"type":"root"}),
    );
    let mut second = assignment(
        "fixture",
        "fixture",
        "Run here: cat text idea; echo second > text; pwd",
        &json!({"type":"copy"}),
    );
    second["after"] = json!([1]);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([in_copies("order", &[first, second])]),
    );
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(receipt["tasks"][1]["copy"], json!({}), "{receipt}");
    let results = report(&mut peer, &parent, n);
    let copy = results[1]["copy"]["copy_path"]
        .as_str()
        .unwrap_or_else(|| panic!("{results:?}"));
    assert_eq!(results[1]["answer"], format!("first\nnew\n{copy}\n"), "{results:?}");
    assert_eq!(changed(Path::new(copy)), ["M text"]);
    assert_eq!(fs::read_to_string(book.join("text")).unwrap(), "first\n");
    let briefs = fs::read_to_string(dir.0.join("briefs")).unwrap();
    assert_eq!(briefs.matches("echo second").count(), 1, "{briefs}");
}

mod review;
mod rounds;
