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
const SHOWS: &str = concat!(
    r#"(d=$(mktemp -d) && trap 'rm -rf -- "$d"' EXIT && "#,
    r#"export GIT_INDEX_FILE="$d/index" && "#,
    "git read-tree $(git rev-parse -q --verify HEAD) lever-start && ",
    "git update-index -q --refresh && ",
    r#"git ls-files -moz --exclude-standard --exclude="${d##*/}/" >"$d/new" && "#,
    r#"export GIT_OBJECT_DIRECTORY="$d" && "#,
    r#"{ test ! -s "$d/new" || git --literal-pathspecs add --ignore-errors "#,
    r#"--pathspec-from-file="$d/new" --pathspec-file-nul; "#,
    "GIT_ALTERNATE_OBJECT_DIRECTORIES=.git/objects git diff --cached --name-status --no-renames lever-start; })",
);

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
fn a_parent_can_revise_one_alternative_but_only_the_person_saves_the_reviewed_versions() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "Start.").unwrap();
    let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let before = files(&book);
    let endings = ["Quiet", "Inviting", "Practical"];
    let members = endings.map(|name| {
        json!({"instance":"fixture","model":"fixture","effort":"high","purpose":name,
            "brief":format!("Run here: printf ' {name}.' >> text; cat text"),"files":["text"]})
    });
    let mut give = in_copies("endings", &members);
    give["arguments"]["alternatives"] = json!(true);
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([give]));
    let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
    assert_eq!(receipt["tasks"].as_array().map(Vec::len), Some(3), "{receipt}");
    let answers = report(&mut peer, &parent, turn);
    let inspect = json!({"op":"versions","thread":parent,"group":receipt["group"]});
    let review = call(&mut peer, inspect.clone());
    assert_eq!(review["reply"], "versions", "{review}");
    let rows = &review["versions"];
    let page = |i: usize| Path::new(rows[i]["copy"]["copy_path"].as_str().unwrap()).join("text");
    for (i, name) in endings.iter().enumerate() {
        assert_eq!(answers[i]["answer"], format!("Start. {name}."));
        assert_eq!(rows[i]["latest"]["excerpt"], answers[i]["answer"]);
        assert_eq!(rows[i]["alternative"]["basis"], rows[0]["alternative"]["basis"]);
        assert_eq!(rows[i]["alternative"], receipt["tasks"][i]["copy"]["alternative"]);
        assert_eq!(rows[i]["latest"]["unattributed"], json!(["text"]));
        assert_eq!(fs::read_to_string(page(i)).unwrap(), answers[i]["answer"]);
    }
    let child = &receipt["tasks"][1]["child"];
    let ask = json!({"instance":"fixture","model":"fixture","effort":"high","continue_child":child,
        "brief":"Run here: printf ' Again.' >> text; cat text"});
    let next = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("again", &[ask])]));
    let continued = tool_results(&mut peer, &parent, next)["replies"][0].clone();
    assert_eq!(&continued["tasks"][0]["child"], child, "{continued}");
    assert_eq!(continued["tasks"][0]["copy"]["copy_id"], rows[1]["copy"]["copy_id"]);
    assert!(continued["tasks"][0]["copy"].get("alternative").is_none());
    assert_eq!(report(&mut peer, &parent, next)[0]["answer"], "Start. Inviting. Again.");
    let updated = call(&mut peer, inspect.clone());
    assert_eq!(updated["versions"][1]["latest"]["turn"], 2, "{updated}");
    assert_eq!(updated["versions"][1]["alternative"], rows[1]["alternative"]);
    assert_ne!(updated["versions"][1]["revision"], rows[1]["revision"]);
    for i in [0, 2] {
        assert_eq!(updated["versions"][i], rows[i]);
    }
    let mut save = inspect;
    save["review"] = updated["review"].clone();
    save["selected"] = json!([rows[1]["task"], rows[2]["task"]]);
    let saved = call(&mut peer, save);
    assert_eq!(saved["reply"], "versions", "{saved}");
    assert!(saved["versions"][0]["alternative"].get("chosen").is_none());
    assert_eq!(saved["versions"][1]["alternative"]["chosen"]["turn"], 2);
    assert_eq!(saved["versions"][2]["alternative"]["chosen"]["turn"], 1);
    assert_eq!(fs::read_to_string(page(0)).unwrap(), "Start. Quiet.");
    assert_eq!(fs::read_to_string(page(1)).unwrap(), "Start. Inviting. Again.");
    assert_eq!(fs::read_to_string(page(2)).unwrap(), "Start. Practical.");
    assert_eq!(files(&book), before);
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
fn a_delegate_uses_the_requested_recovery_point_or_never_receives_the_brief() {
    for git_folder in [false, true] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        if git_folder {
            repo(&book);
        } else {
            fs::create_dir(&book).unwrap();
        }
        fs::write(book.join("text"), "draft").unwrap();
        fs::write(book.join("idea"), "untracked").unwrap();
        fs::write(book.join("private"), "omit").unwrap();
        fs::write(book.join(".env"), "omit").unwrap();
        let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
        let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"Read the draft"}));
        let turn = sent["turn"].as_u64().unwrap();
        turn_events(&mut peer, &parent, turn);
        fs::write(book.join("text"), "later").unwrap();
        fs::remove_file(book.join("idea")).unwrap();
        let before = files(&book);
        let point = json!({"thread":parent,"turn":turn});
        let choice = json!({"type":"copy","start":{"recovery-point":point},"exclude":["private"]});
        let mut missing = choice.clone();
        missing["start"]["recovery-point"]["turn"] = json!(9999);
        let brief = "Run here: cat text idea; echo child > text";
        let members = [
            assignment("fixture", "fixture", brief, &choice),
            assignment("fixture", "fixture", "Run here: echo wrong > text", &missing),
        ];
        let n = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("earlier", &members)]));
        let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let task = &receipt["tasks"][0];
        assert_eq!(task["copy"]["copy_recovery"], point, "{receipt}");
        assert!(
            receipt["tasks"][1]["refusal"]
                .as_str()
                .is_some_and(|text| text.contains("recovery point")),
            "{receipt}"
        );
        let result = report(&mut peer, &parent, n);
        assert_eq!(result[0]["answer"], "draftuntracked", "{result:?}");
        let path = Path::new(task["copy"]["copy_path"].as_str().unwrap());
        assert_eq!(fs::read(path.join("text")).unwrap(), b"child\n");
        assert!(!path.join("private").exists());
        assert!(!path.join(".env").exists());
        if git_folder {
            assert_eq!(git(path, &["show", "lever-start:text"]), "draft");
            assert_eq!(changed(path), ["M text"]);
        }
        assert_eq!(files(&book), before);
        assert_eq!(fs::read_to_string(dir.0.join("briefs")).unwrap().trim(), brief);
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
mod teammates;

#[test]
fn retention_keeps_the_uncommitted_version_a_delegate_started_from_after_the_result_is_committed() {
    use crate::projects::copies::retention::{choose, expire, integrate, wait_removed};

    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let (lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let draft = "my uncommitted draft";
    let mut copies = ["text", "remove"].map(|file| {
        fs::write(book.join(file), draft).unwrap();
        let task = assignment(
            "fixture",
            "fixture",
            &format!("Run here: cat {file}; printf revised > {file}"),
            &json!({"type":"copy"}),
        );
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([in_copies(file, &[task])]));
        let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
        assert_eq!(report(&mut peer, &parent, turn)[0]["answer"], draft);
        git(&book, &["restore", "--", file]);
        (file, receipt["tasks"][0]["copy"].clone())
    });
    copies.sort_by_key(|(_, child)| child["copy_id"].as_str().unwrap().to_owned());
    let [(file, child), (staged, control)] = copies;
    let path = Path::new(child["copy_path"].as_str().unwrap());
    let id = &child["copy_id"];
    fs::write(book.join(file), draft).unwrap();
    let point = integrate(&mut peer, &project, id, file);
    expire(&lever, &point);
    git(&book, &["commit", "-am", "Keep the delegated result"]);
    fs::write(book.join(staged), draft).unwrap();
    git(&book, &["add", staged]);
    let point = integrate(&mut peer, &project, &control["copy_id"], staged);
    expire(&lever, &point);
    let db = rusqlite::Connection::open(lever.state.join("recovery.db")).unwrap();
    let linked = db
        .prepare("SELECT copy FROM copy_applications ORDER BY copy")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(json!(linked), json!([id, control["copy_id"]]));
    choose(&mut peer, "forever", "one-day");
    wait_removed(&lever, &control["copy_id"]);
    let review = call(
        &mut peer,
        json!({"op":"review-copies","type":"project","project":project}),
    );
    assert_eq!(review["copies"].as_array().unwrap().len(), 1, "{review}");
    assert_eq!(review["copies"][0]["copy"]["id"], *id, "{review}");
    assert_eq!(
        review["copies"][0]["work"]["unique"]["paths"],
        json!([file]),
        "{review}"
    );
    assert_eq!(git(&book, &["show", &format!("HEAD:{file}")]), "revised");
    assert_eq!(git(&book, &["show", &format!(":{staged}")]), draft);
    assert_eq!(git(path, &["show", &format!("lever-start:{file}")]), draft);
}

#[test]
fn copy_retention_counts_and_reclaims_personal_and_delegated_work_but_deletion_alone_releases_nothing() {
    for repository in [false, true] {
        check_copy_retention(repository);
    }
}

fn check_copy_retention(repository: bool) {
    use crate::projects::copies::retention::{allocated, choose, expire, integrate, storage, wait_removed};

    let dir = TempDir::new();
    let book = dir.0.join("Book");
    if repository {
        repo(&book);
    } else {
        fs::create_dir(&book).unwrap();
        fs::write(book.join("text"), "start").unwrap();
    }
    let (mut lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let launch = |peer: &mut UnixStream, key: &str| {
        let receipt = call(
            peer,
            json!({"op":"launch-thread","project":project,"request_id":key,
            "instance":"fixture","workspace":{"type":"copy"},"message":"Check the text"}),
        );
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        let thread = receipt["thread_id"].as_str().unwrap();
        wait_until("the copy's turn to finish", || {
            resume(peer, thread)["turns"][0]["state"] == "done"
        });
        receipt
    };
    let own = launch(&mut peer, "personal");
    let abandoned = launch(&mut peer, "abandoned");
    let kept = Path::new(abandoned["copy_path"].as_str().unwrap());
    fs::write(kept.join("draft"), "my only copy").unwrap();
    let deleted = call(&mut peer, json!({"op":"delete","thread":abandoned["thread_id"]}));
    assert_eq!(deleted["reply"], "deleted", "{deleted}");
    let assignment = assignment(
        "fixture",
        "fixture",
        "Run here: printf delegated > result; cat result",
        &json!({"type":"copy"}),
    );
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("book", &[assignment])]));
    let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
    let task = &receipt["tasks"][0];
    assert!(task["copy"]["copy_id"].is_string(), "{receipt}");
    let answers = report(&mut peer, &parent, turn);
    assert_eq!(answers[0]["answer"], "delegated", "{answers:?}");
    let own_path = Path::new(own["copy_path"].as_str().unwrap());
    let child_path = Path::new(task["copy"]["copy_path"].as_str().unwrap());
    if repository {
        assert_eq!(changed(child_path), ["A result"]);
    }
    fs::write(own_path.join("personal"), "own").unwrap();
    let own_point = integrate(&mut peer, &project, &own["copy_id"], "personal");
    let child_point = integrate(&mut peer, &project, &task["copy"]["copy_id"], "result");
    let review = call(
        &mut peer,
        json!({"op":"review-copies","type":"project","project":project}),
    );
    let integrated = review["copies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["copy"]["id"] == task["copy"]["copy_id"])
        .unwrap();
    assert_eq!(integrated["work"], "clean", "{integrated}");
    choose(&mut peer, "forever", "seven-days");
    let total = storage(&mut peer);
    let copies = lever.state.join("copies");
    assert_eq!(total["copies"], 3, "{total}");
    assert_eq!(total["bytes"], allocated(&copies));
    lever.kill_and_wait();
    let restart = || {
        RunningLever::start_raw(
            &dir.0,
            my_uid(),
            my_uid(),
            &["--settings".into(), dir.0.join("settings.json").display().to_string()],
            &[],
        )
    };
    let mut lever = restart();
    let mut peer = handshake(&lever.person);
    assert_eq!(storage(&mut peer), total);
    lever.kill_and_wait();
    expire(&lever, &own_point);
    expire(&lever, &child_point);
    let lever = restart();
    let mut peer = handshake(&lever.person);
    wait_removed(&lever, &own["copy_id"]);
    wait_removed(&lever, &task["copy"]["copy_id"]);
    let page = call(&mut peer, json!({"op":"project-copies","project":project}));
    assert_eq!(page["copies"].as_array().unwrap().len(), 1);
    assert_eq!(page["copies"][0]["copy"]["id"], abandoned["copy_id"]);
    assert!(!own_path.exists());
    assert!(!child_path.exists());
    assert_eq!(fs::read(kept.join("draft")).unwrap(), b"my only copy");
    assert_eq!(fs::read(book.join("personal")).unwrap(), b"own");
    assert_eq!(fs::read(book.join("result")).unwrap(), b"delegated");
    let parent_record = resume(&mut peer, &parent);
    let saved = &parent_record["turns"][turn as usize - 1]["tasks"][0];
    assert_eq!(saved["copy"]["copy_removed"], true, "{saved}");
    assert_eq!(
        resume(&mut peer, own["thread_id"].as_str().unwrap())["turns"][0]["message"],
        "Check the text"
    );
    assert_eq!(
        resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["answer"],
        "delegated"
    );
    let remaining = storage(&mut peer);
    assert_eq!(remaining["retention"], "seven-days");
    assert_eq!(remaining["bytes"], allocated(&lever.state.join("copies")));
    assert_eq!(remaining["copies"], 1);
}
