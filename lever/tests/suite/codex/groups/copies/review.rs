use super::*;
use std::os::unix::fs::{MetadataExt, symlink};

struct Reviews {
    _lever: RunningLever,
    peer: UnixStream,
    parent: String,
    dir: TempDir,
    book: PathBuf,
    base: String,
    first: String,
}

fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

fn own(task: &Value) -> &Path {
    Path::new(task["copy"]["copy_path"].as_str().unwrap_or_else(|| panic!("{task}")))
}

fn again(task: &Value, id: &str, brief: &str) -> Value {
    let mut assignment = assignment(
        "fixture",
        "fixture",
        brief,
        &json!({"type":"copy","start":{"revision":id}}),
    );
    assignment["continue_child"] = task["child"].clone();
    assignment
}

impl Reviews {
    fn new() -> Self {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        let base = repo(&book);
        fs::write(book.join("text"), "reviewed").unwrap();
        fs::write(book.join("library"), "unchanged").unwrap();
        for name in ["lever-base", "lever-previous", "lever-start", "--"] {
            fs::write(book.join(name), "ordinary file").unwrap();
        }
        fs::write(book.join(".gitignore"), "/target/\n").unwrap();
        let first = commit(&book, "change");
        let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
        call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
        Self {
            _lever,
            peer,
            parent,
            dir,
            book,
            base,
            first,
        }
    }

    fn send(&mut self, key: &str, assignments: &[Value]) -> (u64, Value) {
        let call = in_copies(key, assignments);
        let n = send_calls(&self.dir.0, &mut self.peer, &self.parent, json!([call]));
        let receipt = tool_results(&mut self.peer, &self.parent, n)["replies"][0].clone();
        (n, receipt)
    }

    fn first_round(&mut self, count: usize) -> Vec<Value> {
        let workspace =
            json!({"type":"copy","start":{"revision":self.first},"compare_with":self.base,"exclude":["skip"]});
        let task = assignment(
            "fixture",
            "fixture",
            "Run here: mkdir target; echo built > target/output; cat text",
            &workspace,
        );
        let (n, receipt) = self.send("first", &vec![task; count]);
        let tasks = receipt["tasks"]
            .as_array()
            .unwrap_or_else(|| panic!("{receipt}"))
            .clone();
        let results = report(&mut self.peer, &self.parent, n);
        assert_eq!(results.len(), count);
        for result in results {
            assert_eq!(result["answer"], "reviewed", "{result}");
        }
        tasks
    }

    fn fix(&self) -> String {
        fs::write(self.book.join("text"), "corrected").unwrap();
        fs::create_dir(self.book.join("new")).unwrap();
        fs::write(self.book.join("new/answer"), "answer").unwrap();
        fs::remove_file(self.book.join("remove")).unwrap();
        commit(&self.book, "fix")
    }
}

#[test]
fn an_unmerged_reviewers_copy_and_build_survive_archival_and_restart() {
    use crate::projects::copies::storage::{allocated, storage};

    let mut reviews = Reviews::new();
    let task = reviews.first_round(1).remove(0);
    let root = own(&task);
    fs::write(root.join("notes"), "unmerged review").unwrap();
    let archived = call(&mut reviews.peer, json!({"op":"archive","thread":reviews.parent}));
    assert_eq!(archived["reply"], "archived", "{archived}");
    let (lever, mut peer) = super::super::recovery::restart(&reviews.dir.0, &mut reviews._lever);
    let total = storage(&mut peer);
    assert_eq!(total["copies"], 1, "{total}");
    assert_eq!(total["bytes"], allocated(&lever.state.join("copies")));
    assert_eq!(fs::read(root.join("target/output")).unwrap(), b"built\n");
    assert_eq!(fs::read(root.join("notes")).unwrap(), b"unmerged review");
    assert_eq!(git(root, &["rev-parse", "lever-base"]), reviews.base);
    assert_eq!(git(root, &["rev-parse", "lever-start"]), reviews.first);
}

#[test]
fn the_same_reviewer_keeps_its_build_and_both_diffs_while_an_independent_review_starts_fresh() {
    let mut reviews = Reviews::new();
    let first = reviews.first_round(1).remove(0);
    let copy = own(&first);
    let child = first["child"].as_str().unwrap();
    let branch = git(copy, &["branch", "--show-current"]);
    let unchanged = |file: &str| {
        let meta = fs::metadata(copy.join(file)).unwrap();
        (meta.ino(), meta.modified().unwrap())
    };
    let library = unchanged("library");
    let built = unchanged("target/output");
    let fix = reviews.fix();
    fs::write(reviews.book.join("text"), "later local edit").unwrap();
    let check = again(&first, &fix, "Run here: cat target/output text");
    let independent = assignment(
        "fixture",
        "fixture",
        "Run here: test ! -e target && cat text",
        &json!({"type":"copy","start":{"revision":fix},"compare_with":reviews.base}),
    );
    let call = in_copies("again", &[check, independent]);
    let n = send_calls(&reviews.dir.0, &mut reviews.peer, &reviews.parent, json!([call, call]));
    let replies = tool_results(&mut reviews.peer, &reviews.parent, n)["replies"].clone();
    assert_eq!(replies[0], replies[1]);
    let tasks = replies[0]["tasks"].as_array().unwrap_or_else(|| panic!("{replies}"));
    assert_eq!(tasks[0]["child"], child);
    assert_eq!(own(&tasks[0]), copy);
    assert_eq!(tasks[0]["copy"]["copy_id"], first["copy"]["copy_id"]);
    assert_ne!(tasks[1]["child"], child);
    assert_ne!(own(&tasks[1]), copy);
    let answers = report(&mut reviews.peer, &reviews.parent, n);
    assert_eq!(answers[0]["answer"], "built\ncorrected", "{answers:?}");
    assert_eq!(answers[1]["answer"], "corrected");
    let other = tasks[1]["child"].as_str().unwrap();
    assert_eq!(resume(&mut reviews.peer, child)["turns"].as_array().unwrap().len(), 2);
    let fresh = resume(&mut reviews.peer, other);
    assert_eq!(fresh["turns"].as_array().unwrap().len(), 1);
    assert!(!fresh["turns"].to_string().contains("mkdir target"));
    assert_eq!(unchanged("library"), library);
    assert_eq!(unchanged("target/output"), built);
    assert_eq!(git(copy, &["branch", "--show-current"]), branch);
    assert_eq!(git(copy, &["rev-parse", "HEAD"]), fix);
    assert_eq!(git(copy, &["status", "--porcelain"]), "");
    assert_eq!(
        git(copy, &["diff", "lever-previous", "lever-start", "--"]),
        git(&reviews.book, &["diff", &reviews.first, &fix])
    );
    assert_eq!(
        git(copy, &["diff", "lever-base", "lever-start", "--"]),
        git(&reviews.book, &["diff", &reviews.base, &fix])
    );
    assert_eq!(
        fs::read_to_string(reviews.book.join("text")).unwrap(),
        "later local edit"
    );
    let (n, retry) = reviews.send("repeat", &[again(&first, &fix, "Run here: cat text")]);
    assert_eq!(retry["tasks"][0]["child"], child, "{retry}");
    assert_eq!(report(&mut reviews.peer, &reviews.parent, n)[0]["answer"], "corrected");
    assert_eq!(git(copy, &["rev-parse", "--verify", "lever-previous"]), reviews.first);
    fs::write(reviews.book.join("skip"), "excluded").unwrap();
    let third = commit(&reviews.book, "another fix");
    let (n, receipt) = reviews.send("another", &[again(&first, &third, "Run here: cat text")]);
    assert_eq!(receipt["tasks"][0]["child"], child, "{receipt}");
    let results = report(&mut reviews.peer, &reviews.parent, n);
    assert_eq!(results[0]["answer"], "later local edit");
    assert!(!copy.join("skip").exists());
    assert_eq!(git(copy, &["rev-parse", "--verify", "lever-previous"]), fix);
    assert_eq!(git(copy, &["rev-parse", "--verify", "lever-base"]), reviews.base);
    assert_eq!(
        git(copy, &["diff", "--name-only", "lever-previous", "lever-start", "--"]),
        "text"
    );
    assert_eq!(git(copy, &["status", "--porcelain"]), "");
    git(copy, &["fsck", "--no-dangling"]);
    assert_eq!(unchanged("target/output"), built);
}

#[test]
fn a_clean_copy_can_advance_without_a_base_while_a_copy_of_uncommitted_work_stays_put() {
    let mut reviews = Reviews::new();
    fs::write(reviews.book.join("text"), "uncommitted").unwrap();
    let read = |workspace: Value| assignment("fixture", "fixture", "Run here: cat text", &workspace);
    let committed = read(json!({"type":"copy","start":{"revision":reviews.first}}));
    let current = read(json!({"type":"copy"}));
    let (n, first) = reviews.send("first", &[committed, current]);
    let results = report(&mut reviews.peer, &reviews.parent, n);
    assert_eq!(results[0]["answer"], "reviewed");
    assert_eq!(results[1]["answer"], "uncommitted");
    let clean = &first["tasks"][0];
    let dirty = &first["tasks"][1];
    let saved = files(own(dirty));
    let fix = reviews.fix();
    let (n, receipt) = reviews.send(
        "fix",
        &[
            again(clean, &fix, "Run here: cat text"),
            again(dirty, &fix, "Run here: echo unexpected"),
        ],
    );
    assert_eq!(receipt["tasks"][0]["child"], clean["child"], "{receipt}");
    let refusal = receipt["tasks"][1]["refusal"].as_str().unwrap();
    assert!(refusal.contains("uncommitted work"), "{refusal}");
    assert!(refusal.contains("Start a fresh child in a new copy"), "{refusal}");
    let results = report(&mut reviews.peer, &reviews.parent, n);
    assert_eq!(results[0]["answer"], "corrected");
    assert_eq!(results[1]["state"], "refused");
    assert_eq!(git(own(clean), &["for-each-ref", "refs/lever-base"]), "");
    assert_eq!(
        git(own(clean), &["diff", "lever-previous", "lever-start", "--"]),
        git(&reviews.book, &["diff", &reviews.first, &fix])
    );
    assert_eq!(files(own(dirty)), saved);
}

#[test]
fn a_reviewers_own_edits_staged_work_and_commits_never_get_replaced() {
    let mut reviews = Reviews::new();
    let tasks = reviews.first_round(3);
    let fix = reviews.fix();
    for task in &tasks {
        fs::write(own(task).join("text"), "unique work").unwrap();
    }
    git(own(&tasks[1]), &["add", "text"]);
    fs::write(own(&tasks[1]).join("text"), "reviewed").unwrap();
    commit(own(&tasks[2]), "my work");
    refuse(
        &mut reviews,
        &tasks,
        &fix,
        &["edits of its own", "staged edits", "different commit"],
    );
}

#[test]
fn untracked_files_ignored_collisions_and_links_stay_in_place() {
    let mut reviews = Reviews::new();
    let tasks = reviews.first_round(3);
    reviews.fix();
    fs::create_dir(reviews.book.join("target")).unwrap();
    fs::write(reviews.book.join("target/output"), "incoming").unwrap();
    git(&reviews.book, &["add", "-f", "target/output"]);
    let fix = commit(&reviews.book, "track ignored file");
    fs::write(own(&tasks[0]).join("notes"), "only here").unwrap();
    let outside = reviews.dir.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("answer"), "outside").unwrap();
    symlink(&outside, own(&tasks[2]).join("new")).unwrap();
    refuse(&mut reviews, &tasks, &fix, &["untracked files", "ignored build output"]);
    assert_eq!(fs::read_to_string(outside.join("answer")).unwrap(), "outside");
    assert!(own(&tasks[2]).join("new").is_symlink());
}

fn refuse(reviews: &mut Reviews, tasks: &[Value], fix: &str, reasons: &[&str]) {
    let before: Vec<_> = tasks.iter().map(|task| files(own(task))).collect();
    let requests: Vec<_> = tasks
        .iter()
        .map(|task| again(task, fix, "Run here: echo unexpected"))
        .collect();
    let (_, receipt) = reviews.send("fix", &requests);
    let error = receipt["error"].as_str().unwrap_or_else(|| panic!("{receipt}"));
    assert!(error.contains("Start a fresh child in a new copy"), "{error}");
    for reason in reasons {
        assert!(error.contains(reason), "{error}");
    }
    for (task, original) in tasks.iter().zip(before) {
        assert_eq!(files(own(task)), original);
        let history = resume(&mut reviews.peer, task["child"].as_str().unwrap());
        assert_eq!(history["turns"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_hard_stop_while_waiting_for_the_group_leaves_backups_and_refuses_the_partial_copy_on_restart() {
    let mut reviews = Reviews::new();
    let first = reviews.first_round(1).remove(0);
    let root = own(&first);
    let fix = reviews.fix();
    let lock = reviews.book.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    let active = again(&first, &fix, "Run here: echo unexpected");
    let pending = assignment(
        "fixture",
        "fixture",
        "Run here: echo unexpected",
        &json!({"type":"copy"}),
    );
    let call = in_copies("changing", &[active, pending]);
    send_calls(&reviews.dir.0, &mut reviews.peer, &reviews.parent, json!([call]));
    wait_until("the review has a provisional revision", || {
        root.join(".git/refs/lever-previous").exists()
    });
    let (_service, mut peer) = super::super::recovery::restart(&reviews.dir.0, &mut reviews._lever);
    fs::remove_file(lock).unwrap();
    let marker = root.join(".git/lever-update");
    assert!(marker.is_dir());
    let saved = files(root);
    let retry = json!({"instance":"fixture","model":"fixture","effort":"high","brief":"Run here: echo unexpected","continue_child":first["child"]});
    let n = send_calls(
        &reviews.dir.0,
        &mut peer,
        &reviews.parent,
        json!([in_copies("retry", &[retry])]),
    );
    let result = tool_results(&mut peer, &reviews.parent, n);
    assert!(
        result["replies"][0]["error"]
            .as_str()
            .is_some_and(|s| s.contains("interrupted")),
        "{result}"
    );
    assert_eq!(files(root), saved);
    assert_eq!(fs::read(root.join("target/output")).unwrap(), b"built\n");
}
