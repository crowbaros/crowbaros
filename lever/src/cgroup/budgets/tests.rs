use super::*;
use crate::cgroup::{EarlierWork, Inspection};
use crate::log::Log;
use crowbar_protocol::lever::{
    ActivityThread, ProcessRole,
    ResourceLimit::{Maximum, Unlimited},
};
use proptest::prelude::*;
use std::collections::HashSet;
use std::process::{Command, Stdio};

fn manager(root: &Path) -> CgroupManager {
    fs::write(root.join("cgroup.procs"), "").unwrap();
    CgroupManager::init(root.to_owned(), &mut Log::open(root.join("lever.log")).unwrap())
}

fn fixture(root: &Path, project: &str) -> PathBuf {
    let path = root.join("threads/.projects").join(project);
    fs::create_dir_all(&path).unwrap();
    for (file, text) in [
        ("cgroup.events", "populated 0\n"),
        ("cgroup.procs", ""),
        ("cgroup.controllers", "cpu memory\n"),
        ("cgroup.subtree_control", ""),
        ("cpu.max", "max 100000\n"),
        ("cpu.stat", "usage_usec 5000\nnr_throttled 3\n"),
        ("memory.max", "max\n"),
        ("memory.current", "1048576\n"),
        ("memory.events", "high 3\nmax 0\n"),
        ("memory.events.local", "high 3\nmax 0\n"),
    ] {
        fs::write(path.join(file), text).unwrap();
    }
    path
}

fn budget() -> ResourceBudget {
    ResourceBudget {
        cpu_percent: Maximum(50),
        memory_mib: Maximum(256),
    }
}

fn row(thread: &str, project: &str) -> ActivityThread {
    serde_json::from_value(serde_json::json!({
        "thread":thread,"project":project,"title":thread,"working":true,"waiting":false,"outcome":"working",
        "queued":false,"requests":[],"helpers":[],"waits":0,"assignments":0,"processes":[]
    }))
    .unwrap()
}

proptest! {
    #[test]
    fn project_budgets_translate_without_rounding(cpu in 1_u32..=100_000, memory in 64_u32..=4_194_304) {
        let chosen = ResourceBudget { cpu_percent: Maximum(cpu), memory_mib: Maximum(memory) };
        let text = cpu_max(chosen);
        let (quota, period) = text.split_once(' ').unwrap();
        prop_assert_eq!(quota.parse::<u64>().unwrap() * 100, period.parse::<u64>().unwrap() * u64::from(cpu));
        prop_assert_eq!(memory_max(chosen).parse::<u64>().unwrap(), u64::from(memory) << 20);
    }
}

#[test]
fn project_budgets_share_one_allowance_across_concurrent_leaves_and_keep_each_live_owner_once() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let trip = fixture(root.path(), "trip");
    let mut settings = ProjectBudgets::default();
    settings.cpu_percent.default = Maximum(50);
    settings.memory_mib.default = Maximum(256);
    settings.cpu_percent.projects.insert("trip".into(), Maximum(225));
    settings.memory_mib.projects.insert("trip".into(), Maximum(1024));
    let mut children = Vec::new();
    let mut rows = Vec::new();
    for (id, project) in [("editor", "book"), ("review", "book"), ("route", "trip")] {
        let leaf = groups
            .prepare_work(id, Some(project), Some(settings.for_project(project)))
            .unwrap()
            .unwrap();
        let child = Command::new("/bin/sh")
            .args(["-c", "read line"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        children.push(child);
        fs::create_dir(leaf.join("project-action")).unwrap();
        fs::write(leaf.join("project-action/cgroup.procs"), format!("{pid}\n{pid}\n")).unwrap();
        assert_eq!(
            leaf.parent(),
            Some(if project == "book" {
                book.as_path()
            } else {
                trip.as_path()
            })
        );
        assert!(!leaf.join("cpu.max").exists());
        assert_eq!(groups.thread_id_for_pid(pid).as_deref(), Some(id));
        rows.push(row(id, project));
    }
    assert_eq!(fs::read_to_string(book.join("cpu.max")).unwrap(), "50000 100000\n");
    assert_eq!(fs::read_to_string(trip.join("cpu.max")).unwrap(), "225000 100000\n");
    assert_eq!(fs::read_to_string(book.join("memory.max")).unwrap(), "268435456\n");
    assert_eq!(fs::read_to_string(trip.join("memory.max")).unwrap(), "1073741824\n");
    fs::write(book.join("cpu.stat"), "usage_usec 123456\nnr_throttled 7\n").unwrap();
    fs::write(book.join("memory.events"), "max 7\n").unwrap();
    fs::write(trip.join("memory.events.local"), "max 3\n").unwrap();
    let mut owner = crate::cgroup::ProcessOwners::default();
    let editor = children[0].id();
    owner.commands.insert(
        (editor, crate::sys::start_time(editor).unwrap()),
        (7, Some("index".into())),
    );
    let scan = Inspection {
        groups: groups.clone(),
        owners: HashMap::from([("editor".into(), owner)]),
    };
    scan.measure(&mut rows);
    for (thread, child) in rows.iter().zip(&children) {
        assert_eq!(thread.processes.len(), 1);
        assert_eq!(thread.processes[0].pid, child.id());
        assert_eq!(thread.processes[0].project, thread.project);
        assert_eq!(thread.processes[0].role, ProcessRole::ProjectAction);
        assert!(thread.processes[0].turn.is_none());
        assert!(thread.processes[0].helper.is_none());
    }
    fs::write(book.join("editor/project-action/cgroup.procs"), "").unwrap();
    fs::write(book.join("editor/cgroup.procs"), children[0].id().to_string()).unwrap();
    scan.measure(&mut rows);
    assert_eq!(rows[0].processes[0].role, ProcessRole::Command);
    assert_eq!(rows[0].processes[0].turn, Some(7));
    assert_eq!(rows[0].processes[0].helper.as_deref(), Some("index"));
    assert_eq!(rows[1].processes[0].role, ProcessRole::ProjectAction);
    let measured = scan.projects(&rows, Some(&settings), vec![]);
    assert_eq!(measured.len(), 2);
    assert_eq!(measured[0].project, "book");
    assert_eq!(measured[0].cpu_ms, Some(123));
    assert_eq!(measured[0].memory_bytes, Some(1048576));
    assert_eq!(measured[0].throttles, Some(4));
    assert_eq!(measured[0].memory_hits, Some(0));
    assert!(measured[0].cpu().contains("limit reached"));
    assert!(!measured[0].memory().contains("limit reached"));
    assert_eq!(measured[1].project, "trip");
    assert_eq!(measured[1].memory_hits, Some(3));
    assert!(measured[1].memory().contains("limit reached"));
    assert!(!measured[1].cpu().contains("limit reached"));
    settings.memory_mib.projects.insert("trip".into(), Unlimited);
    settings.cpu_percent.default = Maximum(150);
    groups.apply_budgets(&settings);
    assert_eq!(fs::read_to_string(trip.join("memory.max")).unwrap(), "max\n");
    assert_eq!(fs::read_to_string(trip.join("cpu.max")).unwrap(), "225000 100000\n");
    assert_eq!(
        groups.resources("book", Some(settings.for_project("book"))).throttles,
        Some(0)
    );
    assert_eq!(
        groups.resources("trip", Some(settings.for_project("trip"))).memory_hits,
        Some(0)
    );
    for mut child in children {
        drop(child.stdin.take());
        child.wait().unwrap();
    }
    scan.measure(&mut rows);
    assert!(rows.iter().all(|row| row.processes.is_empty()));
}

#[test]
fn project_budgets_keep_live_work_in_its_original_project_then_allow_reassignment_and_removal() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let trip = fixture(root.path(), "trip");
    let old = groups
        .prepare_work("editor", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    assert_eq!(old, book.join("editor"));
    fs::write(old.join("cgroup.events"), "populated 1\n").unwrap();
    assert!(groups.prepare_work("editor", Some("trip"), Some(budget())).is_err());
    assert!(groups.prepare_work("editor", None, None).is_err());
    assert_eq!(groups.placed_project("editor"), Some("book"));
    assert!(!trip.join("editor").exists());
    fs::write(old.join("cgroup.events"), "populated 0\n").unwrap();
    let new = groups
        .prepare_work("editor", Some("trip"), Some(budget()))
        .unwrap()
        .unwrap();
    assert_eq!(new, trip.join("editor"));
    assert_eq!(groups.placed_project("editor"), Some("trip"));
    fs::write(new.join("cgroup.events"), "populated 0\n").unwrap();
    let none = groups.prepare_work("editor", None, None).unwrap().unwrap();
    assert_eq!(none, root.path().join("threads/editor"));
    assert_eq!(groups.placed_project("editor"), None);
    assert!(!none.join("memory.max").exists());
}

#[test]
fn project_budgets_leave_foreign_and_replaced_groups_alone_across_an_upgrade() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let legacy = root.path().join("threads/editor");
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join("cgroup.procs"), "123\n").unwrap();
    fs::write(legacy.join("cgroup.kill"), "untouched").unwrap();
    let foreign = fixture(root.path(), "other");
    fs::write(foreign.join("cgroup.events"), "populated 1\n").unwrap();
    assert!(groups.prepare_work("editor", Some("other"), Some(budget())).is_err());
    assert_eq!(fs::read_to_string(foreign.join("cpu.max")).unwrap(), "max 100000\n");
    assert!(groups.prepare_work("editor", None, None).is_err());
    assert!(
        groups
            .prepare_work("editor", Some("../escape"), Some(budget()))
            .is_err()
    );
    let book = fixture(root.path(), "book");
    let own = groups
        .prepare_work("editor", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    fs::rename(&own, book.join("saved")).unwrap();
    fs::create_dir(&own).unwrap();
    fs::write(own.join("cgroup.procs"), "456\n").unwrap();
    fs::write(own.join("cgroup.kill"), "untouched").unwrap();
    assert!(groups.thread_child_pids("editor", None, &[]).is_empty());
    assert!(groups.prepare_work("editor", Some("book"), Some(budget())).is_err());
    groups.kill_thread_group("editor", &[]);
    for path in [&legacy, &own] {
        assert_eq!(fs::read_to_string(path.join("cgroup.kill")).unwrap(), "untouched");
    }
    let moved = book.with_file_name("original");
    fs::rename(&book, &moved).unwrap();
    std::os::unix::fs::symlink(&foreign, &book).unwrap();
    assert!(groups.prepare_work("helper", Some("book"), Some(budget())).is_err());
    groups.apply_budgets(&ProjectBudgets::default());
    assert_eq!(fs::read_to_string(foreign.join("cpu.max")).unwrap(), "max 100000\n");
    assert_eq!(groups.resources("book", Some(budget())).memory_applied, None);
}

#[test]
fn project_budgets_report_unknown_where_accounting_is_missing_or_the_controller_refuses_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let dir = fixture(root.path(), "book");
    for file in ["cpu.max", "cpu.stat", "memory.current", "memory.events.local"] {
        fs::remove_file(dir.join(file)).unwrap();
    }
    groups.prepare_work("editor", Some("book"), Some(budget())).unwrap();
    assert!(!dir.join("cpu.max").exists());
    fs::write(dir.join("memory.max"), "max\n").unwrap();
    let measured = groups.resources("book", Some(budget()));
    assert_eq!(measured.cpu_applied, None);
    assert_eq!(measured.cpu_ms, None);
    assert_eq!(measured.memory_applied, Some(false));
    assert_eq!(measured.memory_bytes, None);
    assert_eq!(measured.memory_hits, None);
    assert!(measured.cpu().contains("enforcement unknown"));
    assert!(measured.memory().contains("limit not applied"));
    fs::write(dir.join("memory.max"), "invalid\n").unwrap();
    assert_eq!(groups.resources("book", Some(budget())).memory_applied, None);
    let mut off = CgroupManager::disabled();
    assert!(
        off.prepare_work("editor", Some("book"), Some(budget()))
            .unwrap()
            .is_none()
    );
    let report = off.resources("book", Some(budget()));
    assert_eq!((report.cpu_applied, report.memory_applied), (None, None));
}

#[test]
fn project_budgets_count_only_hits_since_the_exact_limit_was_confirmed() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let dir = fixture(root.path(), "book");
    let mut settings = ProjectBudgets::default();
    settings.cpu_percent.default = Maximum(50);
    settings.memory_mib.default = Maximum(256);
    groups.prepare_work("review", Some("book"), Some(budget())).unwrap();
    fs::write(dir.join("cpu.max"), "25000 100000\n").unwrap();
    fs::write(dir.join("cpu.stat"), "nr_throttled 30\n").unwrap();
    fs::write(dir.join("memory.events.local"), "max 4\n").unwrap();
    let changed = groups.resources("book", Some(budget()));
    assert_eq!(changed.cpu_applied, Some(false));
    assert_eq!(changed.throttles, None);
    assert_eq!(changed.memory_hits, Some(4));
    groups.apply_budgets(&settings);
    fs::write(dir.join("cpu.stat"), "nr_throttled 31\n").unwrap();
    let restored = groups.resources("book", Some(budget()));
    assert_eq!(restored.cpu_applied, Some(true));
    assert_eq!(restored.throttles, Some(1));
    assert_eq!(restored.memory_hits, Some(4));
    fs::remove_file(dir.join("memory.events.local")).unwrap();
    fs::write(dir.join("memory.events"), "max 80\n").unwrap();
    let incomplete = groups.resources("book", Some(budget()));
    assert_eq!(incomplete.memory_applied, Some(true));
    assert_eq!(incomplete.memory_hits, None);
    assert!(incomplete.memory().contains("hits unknown"));
}

#[test]
fn project_budgets_never_treat_a_partial_group_as_covering_the_whole_project() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    for (thread, project) in [("editor", "book"), ("planner", "trip")] {
        fixture(root.path(), project);
        groups.prepare_work(thread, Some(project), Some(budget())).unwrap();
    }
    groups.placement_disabled = true;
    groups.prepare_work("review", Some("book"), Some(budget())).unwrap();
    groups.record_fallback_process("review", 42, 0);
    let for_editor = groups.resources_for_thread("editor", "book", Some(budget()));
    assert_eq!(for_editor.memory_bytes, None);
    assert_eq!(for_editor.cpu_applied, None);
    assert_eq!(
        groups
            .resources_for_thread("editor", "trip", Some(budget()))
            .memory_applied,
        None
    );
    let scan = Inspection {
        groups,
        owners: HashMap::new(),
    };
    let reports = scan.projects(&[row("review", "trip")], Some(&ProjectBudgets::default()), vec![]);
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].project, "book");
    assert!(reports[0].memory().contains("enforcement unknown"));
    assert_eq!(reports[0].cpu_ms, None);
    assert_eq!(reports[1].project, "trip");
    assert_eq!(reports[1].cpu_ms, Some(5));
}

#[test]
fn project_budgets_keep_a_standalone_action_while_its_last_worker_drains() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let project = fixture(root.path(), "book");
    let run = "a-run";
    let action = groups.action_dir("book", None, run, None, Some(budget())).unwrap();
    let leaf = action.owner.path.clone();
    let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    fs::write(leaf.join("cgroup.procs"), format!("{}\n", child.id())).unwrap();
    for dir in [&leaf, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    drop(action);
    assert!(!groups.action_ended("book", run));
    groups.apply_budgets(&ProjectBudgets::default());
    let quota = fs::read_to_string(project.join("cpu.max")).unwrap();
    let editor = groups.prepare_work("editor", Some("book"), None);
    let next = groups.action_dir("book", None, "a-check", None, None);
    let report = Inspection {
        groups: groups.clone(),
        owners: HashMap::new(),
    }
    .projects(&[], None, vec![]);
    assert!(child.try_wait().unwrap().is_none());
    child.wait().unwrap();
    assert_eq!(quota, "max 100000\n");
    assert_eq!(editor.unwrap(), Some(project.join("editor")));
    assert!(next.is_some());
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].actions.len(), 1);
    let worker = &report[0].actions[0];
    assert_eq!(worker.pid, child.id());
    assert_eq!(worker.project.as_deref(), Some("book"));
    assert_eq!(worker.role, ProcessRole::ProjectAction);
    drop(next);
    fs::write(leaf.join("cgroup.procs"), "").unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    assert!(groups.action_ended("book", run));
    assert!(groups.action_groups().next().is_none());
}

#[test]
fn project_budgets_allow_a_sibling_removed_during_verification_but_not_a_replacement() {
    for replacement in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let project = Directory::identify(fixture(root.path(), "book")).unwrap();
        let leaf = project.path.join("a-run");
        fs::create_dir(&leaf).unwrap();
        fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
        let verified = project.contains_only(|entry| {
            assert_eq!(entry.path(), leaf);
            fs::rename(&leaf, root.path().join("finished")).unwrap();
            if replacement {
                fs::create_dir(&leaf).unwrap();
                fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
            }
            false
        });
        assert_eq!(verified, !replacement);
    }
}

#[test]
fn project_budgets_count_a_standalone_action_without_creating_a_thread() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let first = groups.action_dir("book", None, "a-run", None, Some(budget())).unwrap();
    let second = groups.action_dir("book", None, "a-test", None, Some(budget())).unwrap();
    assert!(groups.action_dir("book", None, "a-run", None, Some(budget())).is_none());
    let path = &first.owner.path;
    assert_eq!(path, &book.join("a-run"));
    assert_eq!(groups.action_groups().count(), 2);
    drop(second);
    assert_eq!(groups.action_groups().count(), 1);
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    fs::write(path.join("cgroup.procs"), format!("{}\n", child.id())).unwrap();
    let scan = Inspection {
        groups,
        owners: HashMap::new(),
    };
    let report = scan.projects(&[], None, vec![]);
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].project, "book");
    assert_eq!(report[0].actions.len(), 1);
    let action = &report[0].actions[0];
    assert_eq!(action.pid, child.id());
    assert_eq!(action.role, ProcessRole::ProjectAction);
    assert_eq!(action.project.as_deref(), Some("book"));
    drop(child.stdin.take());
    child.wait().unwrap();
    assert!(scan.projects(&[], None, vec![]).is_empty());
}

#[test]
fn project_budgets_refuse_a_replaced_owner_while_a_worker_is_starting() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let first = groups.action_dir("book", None, "a-run", None, Some(budget())).unwrap();
    let second = groups
        .action_dir("book", Some("writer"), "a-write", None, Some(budget()))
        .unwrap();
    fs::rename(&book, book.with_file_name("original")).unwrap();
    fs::create_dir_all(book.join("writer")).unwrap();
    for action in [first, second] {
        let Err(error) = action.open() else { panic!() };
        assert!(error.to_string().contains("replaced"));
    }
    assert!(!book.join("a-run").exists());
    assert!(!book.join("writer/project-action").exists());
}

#[test]
fn project_budgets_recover_only_the_known_nested_action_in_each_layout() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let action = |owner: &str| {
        let path = root.path().join("threads").join(owner);
        let nested = path.join("project-action");
        fs::create_dir_all(&nested).unwrap();
        fs::write(path.join("cgroup.kill"), "").unwrap();
        fs::write(nested.join("cgroup.kill"), "").unwrap();
        fs::write(nested.join("cgroup.events"), "populated 1\n").unwrap();
        nested
    };
    fixture(root.path(), "book");
    let group = groups
        .prepare_work("review", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let saved = HashMap::from([("review".into(), groups.saved_group("review").unwrap())]);
    let legacy = action("editor");
    let current = action(".projects/book/review");
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let other = action(".projects/trip/review");
    let foreign = action("review");
    let mut groups = manager(root.path());
    groups.recover_work(
        &std::collections::HashSet::from(["editor".into(), "review".into()]),
        &saved,
    );
    for path in [legacy, current] {
        assert_eq!(fs::read_to_string(path.join("cgroup.kill")).unwrap(), "1\n");
        assert_eq!(
            fs::read_to_string(path.parent().unwrap().join("cgroup.kill")).unwrap(),
            ""
        );
    }
    for path in [foreign, other] {
        assert_eq!(fs::read_to_string(path.join("cgroup.kill")).unwrap(), "");
    }
    assert!(groups.project_action_running("editor"));
    assert!(groups.leaf_dir("editor").is_none());
    assert!(groups.project_action_running("review"));
    assert_eq!(groups.leaf_dir("review"), Some(group));
}

#[test]
fn project_budgets_recognize_only_the_registered_owner_and_never_elevate_an_unknown_group() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    fixture(root.path(), "book");
    let leaf = groups
        .prepare_work("editor", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    groups.prepare_work("reader", None, None).unwrap();
    let action = groups.action_dir("book", None, "a-run", None, Some(budget())).unwrap();
    let run = &action.owner.path;
    let owner = |path: &str| groups.verified_owner(&format!("0::{path}\n"), "/lever");
    for (path, id) in [
        ("/lever/threads/.projects/book/editor", "editor"),
        ("/lever/threads/.projects/book/editor/project-action", "editor"),
        ("/lever/threads/reader/tool", "reader"),
        ("/lever/threads/.projects/book/a-run", "a-run"),
    ] {
        assert_eq!(owner(path).unwrap().as_deref(), Some(id));
    }
    for path in [
        "/lever/threads/.projects",
        "/lever/threads/.projects/book",
        "/lever/threads/.projects/trip/editor/project-action",
        "/lever/threads/.projects/trip/a-run",
        "/lever/threads/.projects/book/reader",
        "/lever/threads/.projects/book/editor (deleted)",
        "/lever/threads/editor",
        "/lever/threads/unclaimed",
        "/lever/threads/.projects/book/editor/../reader",
    ] {
        assert!(owner(path).is_err(), "{path}");
    }
    assert!(groups.verified_owner("", "/lever").is_err());
    for path in ["/", "/crowbar-bus", "/lever/lever", "/another/threads/reader"] {
        assert_eq!(owner(path).unwrap(), None, "{path}");
    }
    fs::rename(&leaf, leaf.with_file_name("moved")).unwrap();
    fs::create_dir(&leaf).unwrap();
    assert!(owner("/lever/threads/.projects/book/editor").is_err());
    fs::rename(run, run.with_file_name("old-run")).unwrap();
    fs::create_dir(run).unwrap();
    assert!(owner("/lever/threads/.projects/book/a-run").is_err());
    assert_eq!(groups.action_groups().count(), 0);
}

#[test]
fn machine_activity_a_reused_group_number_cannot_hide_a_command_or_an_adopted_worker() {
    if !sys::in_reaper_test() {
        return;
    }
    for older in [true, false] {
        command_in_reused_group(older);
    }
}

fn command_in_reused_group(older: bool) {
    use std::io::{BufRead, BufReader};

    let program = r#"import os, subprocess, sys
command = subprocess.Popen(["sleep", "30"], start_new_session=True)
print(command.pid, flush=True)
launcher = os.fork()
if launcher == 0:
    os.setpgid(0, 0)
    worker = subprocess.Popen(["sleep", "30"])
    print(worker.pid, flush=True)
    os._exit(0)
os.waitpid(launcher, 0)
print(launcher, flush=True)
sys.stdin.read()
"#;
    let mut harness = sys::spawn_harness("python3", &["-I".into(), "-c".into(), program.into()], &[], &[]).unwrap();
    let mut lines = BufReader::new(harness.stdout.take().unwrap()).lines();
    let [command, worker, launcher] = std::array::from_fn(|_| lines.next().unwrap().unwrap().parse::<u32>().unwrap());
    let children = [command, worker];
    let exits = children.map(|pid| sys::PidFd::open(pid).unwrap());
    let mut groups = CgroupManager::disabled();
    groups.prepare_work("other", Some("book"), None).unwrap();
    groups.prepare_work("current", Some("trip"), None).unwrap();
    groups.record_fallback_process("other", command, sys::start_time(command).unwrap() - 1);
    let birth = sys::start_time(worker).unwrap();
    let stale = if older { birth - 1 } else { birth + 1 };
    groups.record_fallback_process("other", launcher, stale);
    groups.record_fallback_process("current", harness.id(), sys::start_time(harness.id()).unwrap());
    let mut rows = [row("other", "book"), row("current", "trip")];
    Inspection {
        groups: groups.clone(),
        owners: HashMap::new(),
    }
    .measure(&mut rows);
    let visible = groups.thread_child_pids("current", Some(harness.id()), &[]);
    let owner = groups.thread_id_for_pid(worker);
    let stale_stop = groups.claim_fallback(worker, (launcher, stale));
    let stale_wait = groups.pid_belongs_to_thread("other", worker, None, &[]);
    let mut pending = {
        let _pass = sys::cleanup_pass();
        groups.kill_thread_group("current", &[])
    };
    while let Some(tree) = pending.pop() {
        std::thread::sleep(tree.next.saturating_duration_since(Instant::now()));
        let _pass = sys::cleanup_pass();
        pending.extend(groups.kill_fallback_tree(tree, &[]));
    }
    harness.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while exits.iter().any(|fd| !fd.has_exited()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped = exits.map(|fd| {
        let ended = fd.has_exited();
        if !ended {
            let _ = fd.terminate(true);
        }
        ended
    });
    reap_workers(&children, &[]);
    assert_eq!(owner.as_deref(), Some("current"));
    assert!(!stale_stop && !stale_wait);
    assert_eq!(stopped, [true, true]);
    assert!(rows[0].processes.is_empty());
    for child in children {
        assert!(visible.contains(&child));
        assert!(
            rows[1]
                .processes
                .iter()
                .any(|p| p.pid == child && p.project.as_deref() == Some("trip"))
        );
    }
}

#[test]
fn machine_activity_drops_a_delayed_inspection_after_pruning_a_reused_group() {
    use crate::cgroup::tests::group_child;

    if !sys::in_reaper_test() {
        return;
    }
    let mut leader = group_child(0);
    let group = leader.id();
    let birth = sys::start_time(group).unwrap();
    let mut worker = group_child(i32::try_from(group).unwrap());
    let mut groups = CgroupManager::disabled();
    groups.prepare_work("earlier", Some("book"), None).unwrap();
    groups.prepare_work("current", Some("trip"), None).unwrap();
    groups.record_fallback_process("earlier", group, birth - 1);
    let delayed = Inspection {
        groups: groups.clone(),
        owners: HashMap::new(),
    };
    groups.prune_fallback_groups("earlier", &[]);
    groups.record_fallback_process("current", group, birth);
    assert!(leader.wait().unwrap().success());
    let mut rows = [row("earlier", "book")];
    delayed.measure(&mut rows);
    let owner = groups.thread_id_for_pid(worker.id());
    assert!(worker.wait().unwrap().success());
    assert_eq!(owner.as_deref(), Some("current"));
    assert!(!delayed.placements().current());
    assert!(rows[0].processes.is_empty());
}

#[test]
fn project_budgets_never_assign_an_orphan_in_an_unrecognized_leaf_by_process_group() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    fixture(root.path(), "book");
    groups.prepare_work("editor", Some("book"), Some(budget())).unwrap();
    let mut leader = crate::cgroup::tests::group_child(0);
    let group = leader.id();
    let mut worker = crate::cgroup::tests::group_child(i32::try_from(group).unwrap());
    let process = sys::LiveProcess::read(worker.id()).unwrap();
    let birth = sys::start_time(group).unwrap();
    groups.record_fallback_process("other", group, birth);
    let mut running = groups.clone();
    groups.record_ending_group("other", (group, birth));
    assert!(worker.wait().unwrap().success());
    groups.root_dir = Some(PathBuf::from("/sys/fs/cgroup/example"));
    let orphan = |path: &str| crate::sys::ReapedOrphan {
        pid: process.pid,
        command: None,
        pgrp: Some(process.group),
        session: Some(process.session),
        start_time: Some(process.started),
        proc_cgroup: Some(format!("0::{path}\n")),
        status: crate::sys::decode_wait_status(0),
    };
    let owner = |path| groups.thread_id_for_orphan(&orphan(path));
    let stopping = |path| {
        let (thread, member) = groups.orphan_owner(&orphan(path)).unwrap();
        member.is_some_and(|process| groups.ending_member(&thread, process))
    };
    assert!(!stopping("/example/threads/.projects/book/editor/task"));
    assert!(stopping("/example/lever"));
    assert_eq!(
        owner("/example/threads/.projects/book/editor/task").as_deref(),
        Some("editor")
    );
    assert_eq!(owner("/example/threads/.projects/trip/editor"), None);
    assert_eq!(owner("/example/threads/editor"), None);
    assert_eq!(owner("/example/lever").as_deref(), Some("other"));
    running.root_dir.clone_from(&groups.root_dir);
    let moved = orphan("/example/threads/.projects/book/editor/task");
    assert_eq!(running.thread_id_for_orphan(&moved).as_deref(), Some("editor"));
    assert!(running.empty_fallback_owners().next().is_none());
    assert!(running.tracks_fallback("other", (group, birth)));
    assert!(leader.wait().unwrap().success());
    for (thread, group) in running.empty_fallback_owners().collect::<Vec<_>>() {
        running.prune_empty_fallback_group(&thread, group);
    }
    assert!(!running.tracks_fallback("other", (group, birth)));
}

#[test]
fn project_budgets_restart_recovers_a_surviving_process_without_blocking_a_sibling() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let leaf = before
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    fs::write(leaf.join("cgroup.procs"), format!("{pid}\n")).unwrap();
    fs::write(leaf.join("cgroup.kill"), "").unwrap();
    for dir in [&leaf, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    drop(before);
    let mut recovered = manager(root.path());
    let known = std::collections::HashSet::from(["writer".into()]);
    assert!(recovered.recover_work(&known, &saved).is_empty());
    assert_eq!(recovered.placed_project("writer"), Some("book"));
    let mut rows = [row("writer", "book")];
    Inspection {
        groups: recovered.clone(),
        owners: HashMap::new(),
    }
    .measure(&mut rows);
    assert_eq!(rows[0].processes.len(), 1);
    assert_eq!(rows[0].processes[0].pid, pid);
    assert!(rows[0].retired);
    let sibling = recovered
        .prepare_work("editor", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    assert_eq!(sibling, project.join("editor"));
    assert_eq!(recovered.thread_child_pids("writer", None, &[]), [pid]);
    assert!(recovered.retired("writer"));
    fs::write(sibling.join("cgroup.kill"), "untouched").unwrap();
    drop(child.stdin.take());
    child.wait().unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    recovered.kill_thread_group("writer", &[]);
    assert_eq!(fs::read_to_string(leaf.join("cgroup.kill")).unwrap(), "1\n");
    assert_eq!(fs::read_to_string(sibling.join("cgroup.kill")).unwrap(), "untouched");
}

#[test]
fn project_budgets_restart_stops_only_the_recorded_standalone_action() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let run = "a-0123456789ab";
    let action = before.action_dir("book", None, run, None, Some(budget())).unwrap();
    let leaf = action.owner.path.clone();
    let path = root.path().join("store.sqlite");
    let store = crate::store::Store::open(&path, 1).unwrap();
    store.save_group(run, Some(&before.saved_group(run).unwrap())).unwrap();
    drop(store);
    let foreign = root.path().join("threads/.projects/trip").join(run);
    fs::create_dir_all(&foreign).unwrap();
    for dir in [&leaf, &foreign] {
        fs::write(dir.join("cgroup.kill"), "untouched").unwrap();
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    fs::write(leaf.join("cgroup.kill"), "").unwrap();
    fs::write(project.join("cgroup.events"), "populated 1\n").unwrap();
    drop(action);
    drop(before);
    let mut recovered = manager(root.path());
    let store = crate::store::Store::open(&path, 2).unwrap();
    let saved = store.saved_groups().unwrap();
    assert!(
        recovered
            .recover_work(&store.project_action_owners().unwrap(), &saved)
            .is_empty()
    );
    assert_eq!(fs::read_to_string(leaf.join("cgroup.kill")).unwrap(), "1\n");
    assert_eq!(fs::read_to_string(foreign.join("cgroup.kill")).unwrap(), "untouched");
    assert!(recovered.leaf_dir(run).is_none());
    let sibling = recovered.prepare_work("editor", Some("book"), Some(budget())).unwrap();
    assert_eq!(sibling, Some(project.join("editor")));
}

#[test]
fn project_budgets_releases_an_unreadable_standalone_copy_after_its_leaf_is_removed() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let run = "a-run";
    let action = before.action_dir("book", None, run, Some("draft"), None).unwrap();
    let leaf = project.join(run);
    mark_populated(&leaf);
    let saved = HashMap::from([(run.into(), before.saved_group(run).unwrap())]);
    drop(action);
    let restore = fs::metadata(&project).unwrap().permissions();
    fs::set_permissions(&project, fs::Permissions::from_mode(0o000)).unwrap();
    let mut groups = manager(root.path());
    groups.recover_work(&HashSet::new(), &saved);
    assert!(groups.action_uses_copy("book", "draft"));
    fs::set_permissions(&project, restore).unwrap();
    fs::remove_dir_all(&leaf).unwrap();
    groups.confirm_vacancies(|_, _| true);
    let mut released = false;
    groups.release_drained_copies(|owner, id, _| {
        released = owner == run && id == "draft";
        released
    });
    assert!(!groups.action_uses_copy("book", "draft"));
    assert!(released);
}

#[test]
fn project_budgets_forget_a_standalone_action_that_drains_during_recovery() {
    use rustix::fs::{CWD, Mode, mkfifoat};

    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let run = "a-run";
    let action = before.action_dir("book", None, run, Some("draft"), None).unwrap();
    let mut value = serde_json::to_value(before.saved_group(run).unwrap()).unwrap();
    value["absent"] = true.into();
    let saved = HashMap::from([(run.into(), serde_json::from_value(value).unwrap())]);
    fs::write(project.join(run).join("cgroup.kill"), "").unwrap();
    drop(action);
    let events = project.join(run).join("cgroup.events");
    mkfifoat(CWD, &events, Mode::RUSR | Mode::WUSR).unwrap();
    let mut groups = manager(root.path());
    let updates = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut first = OpenOptions::new().write(true).open(&events).unwrap();
            fs::remove_file(&events).unwrap();
            fs::write(&events, "populated 0\n").unwrap();
            writeln!(first, "populated 1").unwrap();
        });
        groups.recover_work(&HashSet::new(), &saved)
    });
    assert!(!groups.action_uses_copy("book", "draft"));
    assert!(matches!(updates.as_slice(), [(owner, None)] if owner == run));
}

#[test]
fn project_budgets_release_an_interrupted_standalone_copy_only_after_its_own_group_drains() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let run = "a-run";
    let action = before.action_dir("book", None, run, Some("draft"), None).unwrap();
    let leaf = project.join(run);
    mark_populated(&leaf);
    let mut value = serde_json::to_value(before.saved_group(run).unwrap()).unwrap();
    value["absent"] = true.into();
    let saved = HashMap::from([(run.into(), serde_json::from_value(value).unwrap())]);
    drop(action);
    let recover = || {
        let mut groups = manager(root.path());
        groups.recover_work(&HashSet::new(), &saved);
        groups.release_drained_copies(|_, _, _| panic!("unverified action"));
        assert!(groups.action_uses_copy("book", "draft"));
        groups
    };
    let mut held = recover();
    let old = root.path().join("old");
    fs::rename(&leaf, &old).unwrap();
    fs::create_dir(&leaf).unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    recover();
    held.release_drained_copies(|_, _, _| panic!("the replacement is empty"));
    fs::rename(&project, root.path().join("prior")).unwrap();
    fs::create_dir(&project).unwrap();
    fs::rename(&old, &leaf).unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    recover();
    held.release_drained_copies(|_, _, _| false);
    assert!(held.action_uses_copy("book", "draft"));
    held.release_drained_copies(|owner, id, _| owner == run && id == "draft");
    assert!(!held.action_uses_copy("book", "draft"));
}

#[test]
fn project_budgets_restart_forgets_an_interrupted_standalone_action_without_touching_its_replacement() {
    interrupted_standalone(true);
}

#[test]
fn project_budgets_restart_forgets_an_interrupted_standalone_action_without_the_root() {
    interrupted_standalone(false);
}

fn interrupted_standalone(available: bool) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.sqlite");
    let store = crate::store::Store::open(&path, 1).unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let run = "a-0123456789ab";
    let action = before.action_dir("book", None, run, None, Some(budget())).unwrap();
    let leaf = action.owner.path.clone();
    store.save_group(run, before.saved_group(run).as_ref()).unwrap();
    fs::write(leaf.join("cgroup.kill"), "").unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(project.join("cgroup.events"), "populated 1\n").unwrap();
    drop(action);
    drop(before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_results BEFORE INSERT ON meta WHEN NEW.key GLOB 'process_group:*'
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let mut interrupted = manager(root.path());
    assert!(
        store
            .recover_groups(|saved| interrupted.recover_work(&HashSet::new(), saved))
            .is_err()
    );
    assert_eq!(fs::read(leaf.join("cgroup.kill")).unwrap(), b"1\n");
    db.execute_batch("DROP TRIGGER refuse_results").unwrap();
    drop(db);
    drop(store);
    fs::rename(&leaf, root.path().join("earlier")).unwrap();
    fs::create_dir(&leaf).unwrap();
    fs::write(leaf.join("cgroup.kill"), "").unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
    let store = crate::store::Store::open(&path, 2).unwrap();
    assert!(store.saved_groups().unwrap().contains_key(run));
    let mut next = if available {
        manager(root.path())
    } else {
        CgroupManager::disabled()
    };
    store
        .recover_groups(|saved| next.recover_work(&HashSet::new(), saved))
        .unwrap();
    assert_eq!(fs::read(leaf.join("cgroup.kill")).unwrap(), b"");
    assert!(next.action_groups().next().is_none());
    assert!(!store.saved_groups().unwrap().contains_key(run));
    assert_eq!(
        next.prepare_work("writer", Some("book"), Some(budget())).is_err(),
        available
    );
}

#[test]
fn project_budgets_restart_refuses_reused_identities_after_a_populated_replacement() {
    reused_group_identities(Replacement::Populated);
}

#[test]
fn project_budgets_restart_refuses_reused_identities_after_a_file_or_link_replaces_the_project() {
    reused_group_identities(Replacement::File);
    reused_group_identities(Replacement::Link);
}

enum Replacement {
    Populated,
    File,
    Link,
}

fn mark_populated(dir: &Path) {
    fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(dir.join("cgroup.kill"), "").unwrap();
}

fn save_group_pair(root: &Path, store: &crate::store::Store, run: &str) -> (PathBuf, PathBuf) {
    let mut before = manager(root);
    let project = fixture(root, "book");
    let action = before.action_dir("book", None, run, None, Some(budget())).unwrap();
    let leaf = before
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let nested = leaf.join("project-action");
    fs::create_dir(&nested).unwrap();
    for dir in [&project, &leaf, &nested, &project.join(run)] {
        mark_populated(dir);
    }
    for id in ["writer", run] {
        store.save_group(id, before.saved_group(id).as_ref()).unwrap();
    }
    drop(action);
    (project, nested)
}

#[test]
fn project_budgets_restart_preserves_only_the_matching_project_when_leaf_lookup_is_denied() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        return;
    }
    for replaced in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.sqlite");
        let store = crate::store::Store::open(&path, 1).unwrap();
        let run = "a-0123456789ab";
        let (project, nested) = save_group_pair(root.path(), &store, run);
        let prior = root.path().join("prior");
        if replaced {
            fs::rename(&project, &prior).unwrap();
            fs::create_dir(&project).unwrap();
        }
        let known = HashSet::from(["writer".to_owned()]);
        let mut blocked = manager(root.path());
        fs::set_permissions(&project, fs::Permissions::from_mode(0o600)).unwrap();
        let denied = fs::symlink_metadata(project.join("writer")).unwrap_err();
        let result = store.recover_groups(|saved| blocked.recover_work(&known, saved));
        fs::set_permissions(&project, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
        result.unwrap();
        assert!(blocked.thread_dir("writer").is_none());
        assert!(blocked.prepare_work("writer", Some("trip"), None).is_err());
        assert!(blocked.action_groups().next().is_none());
        drop(store);
        if replaced {
            fs::remove_dir(&project).unwrap();
            fs::rename(&prior, &project).unwrap();
        }
        let store = crate::store::Store::open(&path, 2).unwrap();
        let mut later = manager(root.path());
        store.recover_groups(|saved| later.recover_work(&known, saved)).unwrap();
        let expected = if replaced { "" } else { "1\n" };
        assert_eq!(fs::read_to_string(nested.join("cgroup.kill")).unwrap(), expected);
        assert_eq!(
            fs::read_to_string(project.join(run).join("cgroup.kill")).unwrap(),
            expected
        );
        assert_eq!(store.saved_groups().unwrap().contains_key(run), !replaced);
        assert_eq!(later.thread_dir("writer").is_some(), !replaced);
        assert!(later.prepare_work("writer", Some("trip"), None).is_err());
    }
}

fn reused_group_identities(replacement: Replacement) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.sqlite");
    let store = crate::store::Store::open(&path, 1).unwrap();
    let run = "a-0123456789ab";
    let (project, nested) = save_group_pair(root.path(), &store, run);
    let prior = root.path().join("prior");
    fs::rename(&project, &prior).unwrap();
    match replacement {
        Replacement::Populated => {
            fixture(root.path(), "book");
            for id in ["writer", run] {
                let dir = project.join(id);
                fs::create_dir(&dir).unwrap();
                mark_populated(&dir);
            }
        }
        Replacement::File => fs::write(&project, "").unwrap(),
        Replacement::Link => std::os::unix::fs::symlink(&prior, &project).unwrap(),
    }
    let known = HashSet::from(["writer".to_owned()]);
    let mut displaced = manager(root.path());
    store
        .recover_groups(|saved| displaced.recover_work(&known, saved))
        .unwrap();
    assert!(matches!(
        displaced.retirement("writer", None, &[]),
        EarlierWork::Unverified
    ));
    assert!(displaced.prepare_work("writer", Some("trip"), None).is_err());
    if matches!(replacement, Replacement::Populated) {
        assert_eq!(fs::read(project.join(run).join("cgroup.kill")).unwrap(), b"");
    }
    drop(store);
    fs::rename(&project, root.path().join("replacement")).unwrap();
    fs::rename(&prior, &project).unwrap();
    let store = crate::store::Store::open(&path, 2).unwrap();
    let mut later = manager(root.path());
    store.recover_groups(|saved| later.recover_work(&known, saved)).unwrap();
    assert_eq!(fs::read(nested.join("cgroup.kill")).unwrap(), b"");
    assert_eq!(fs::read(project.join(run).join("cgroup.kill")).unwrap(), b"");
    assert!(!store.saved_groups().unwrap().contains_key(run));
    assert!(matches!(later.retirement("writer", None, &[]), EarlierWork::Unverified));
    assert!(later.thread_dir("writer").is_none());
    assert!(later.prepare_work("writer", Some("trip"), None).is_err());
}

#[test]
fn project_budgets_restart_uses_the_original_placement_after_a_move_and_refuses_replacements() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let leaf = before
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    let moved = std::collections::HashSet::from(["writer".into()]);
    let mark = |dir: &Path| {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
    };
    mark(&project);
    mark(&leaf);
    let other = fixture(root.path(), "trip").join("writer");
    fs::create_dir_all(other.join("project-action")).unwrap();
    mark(&other);
    mark(&other.join("project-action"));
    drop(before);
    let mut unknown = manager(root.path());
    unknown.recover_work(&Default::default(), &saved);
    assert!(unknown.leaf_dir("writer").is_none());
    let mut recovered = manager(root.path());
    recovered.recover_work(&moved, &saved);
    assert_eq!(recovered.placed_project("writer"), Some("book"));
    assert!(recovered.prepare_work("writer", Some("trip"), Some(budget())).is_err());
    assert_eq!(
        fs::read_to_string(other.join("project-action/cgroup.kill")).unwrap(),
        ""
    );
    fs::rename(&leaf, project.join("prior")).unwrap();
    fs::create_dir_all(leaf.join("project-action")).unwrap();
    mark(&leaf);
    mark(&leaf.join("project-action"));
    let mut replaced = manager(root.path());
    replaced.recover_work(&moved, &saved);
    assert!(replaced.leaf_dir("writer").is_none());
    replaced.kill_thread_group("writer", &[]);
    assert_eq!(fs::read_to_string(leaf.join("project-action/cgroup.kill")).unwrap(), "");
    assert_eq!(fs::read_to_string(leaf.join("cgroup.kill")).unwrap(), "");
    assert!(!replaced.retired("writer"));
    assert!(!replaced.project_action_idle("writer"));
    assert!(replaced.project_action_running("writer"));
    assert!(replaced.prepare_work("writer", Some("trip"), Some(budget())).is_err());
}

#[test]
fn project_budgets_live_settings_cannot_trust_a_registered_name_after_replacement() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let project = fixture(root.path(), "book");
    let leaf = groups
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let action = groups.action_dir("book", None, "a-test", None, Some(budget())).unwrap();
    for dir in [&leaf, &action.owner.path, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    for path in [&leaf, &action.owner.path] {
        assert_eq!(groups.resources("book", Some(budget())).cpu_ms, Some(5));
        let saved = root.path().join("away");
        fs::rename(path, &saved).unwrap();
        fs::create_dir(path).unwrap();
        fs::write(path.join("cgroup.events"), "populated 1\n").unwrap();
        let readings = groups.resources("book", Some(budget()));
        assert_eq!((readings.cpu_ms, readings.memory_bytes), (None, None));
        groups.apply_budgets(&ProjectBudgets::default());
        assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
        assert_eq!(fs::read_to_string(project.join("memory.max")).unwrap(), "268435456\n");
        fs::remove_file(path.join("cgroup.events")).unwrap();
        fs::remove_dir(path).unwrap();
        fs::rename(&saved, path).unwrap();
    }
}

#[test]
fn project_budgets_live_settings_leave_unidentified_work_alone() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let project = fixture(root.path(), "book");
    let leaf = groups
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let other = project.join("other");
    fs::create_dir(&other).unwrap();
    for dir in [&leaf, &other, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    groups.apply_budgets(&ProjectBudgets::default());
    let readings = groups.resources("book", Some(budget()));
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
    assert_eq!(fs::read_to_string(project.join("memory.max")).unwrap(), "268435456\n");
    assert_eq!((readings.cpu_ms, readings.memory_bytes), (None, None));
    assert_eq!((readings.cpu_applied, readings.memory_applied), (None, None));
    for id in ["editor", "writer"] {
        assert!(
            groups
                .prepare_work(id, Some("book"), Some(ResourceBudget::default()))
                .is_err()
        );
    }
    assert!(
        groups
            .action_dir("book", None, "a-later", None, Some(ResourceBudget::default()))
            .is_none()
    );
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
    assert_eq!(fs::read_to_string(project.join("memory.max")).unwrap(), "268435456\n");
    fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
    groups.apply_budgets(&ProjectBudgets::default());
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "max 100000\n");
    assert_eq!(fs::read_to_string(project.join("memory.max")).unwrap(), "max\n");
}

#[test]
fn project_budgets_live_settings_need_confirmed_empty_direct_membership() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let project = fixture(root.path(), "book");
    groups.prepare_work("writer", Some("book"), Some(budget())).unwrap();
    let members = project.join("cgroup.procs");
    for value in [Some("123\n"), None] {
        if let Some(value) = value {
            fs::write(&members, value).unwrap();
        } else {
            fs::remove_file(&members).unwrap();
        }
        groups.apply_budgets(&ProjectBudgets::default());
        let readings = groups.resources("book", Some(budget()));
        assert_eq!((readings.cpu_ms, readings.memory_bytes), (None, None));
        assert_eq!((readings.cpu_applied, readings.memory_applied), (None, None));
        assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
        assert_eq!(fs::read_to_string(project.join("memory.max")).unwrap(), "268435456\n");
    }
    fs::write(members, "").unwrap();
    groups.apply_budgets(&ProjectBudgets::default());
    let readings = groups.resources("book", Some(ResourceBudget::default()));
    assert_eq!(
        (readings.cpu_applied, readings.memory_applied),
        (Some(true), Some(true))
    );
}

#[test]
fn project_budgets_restart_refuses_to_apply_limits_to_an_unidentified_sibling() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let leaf = before
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let other = project.join("other");
    fs::create_dir(&other).unwrap();
    for dir in [&leaf, &other, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    let known = std::collections::HashSet::from(["writer".into()]);
    let mut recovered = manager(root.path());
    recovered.recover_work(&known, &saved);
    assert_eq!(recovered.leaf_dir("writer"), Some(leaf));
    assert!(recovered.leaf_dir("other").is_none());
    recovered.apply_budgets(&ProjectBudgets::default());
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
    assert_eq!(recovered.resources("book", Some(budget())).cpu_applied, None);
    assert!(recovered.prepare_work("editor", Some("book"), Some(budget())).is_err());
    fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
    recovered.apply_budgets(&ProjectBudgets::default());
    let readings = recovered.resources("book", Some(ResourceBudget::default()));
    let editor = recovered.prepare_work("editor", Some("book"), Some(budget()));
    assert!(editor.is_ok(), "{editor:?} {readings:?}");
    assert_eq!((readings.cpu_ms, readings.memory_bytes), (Some(5), Some(1048576)));
    assert_eq!(
        (readings.cpu_applied, readings.memory_applied),
        (Some(true), Some(true))
    );
    assert!(recovered.retired("writer"));
}

#[test]
fn project_budgets_restart_checks_membership_again_when_the_parent_becomes_readable() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let leaf = before
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    for dir in [&leaf, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    let members = project.join("cgroup.procs");
    fs::remove_file(&members).unwrap();
    let mut recovered = manager(root.path());
    recovered.recover_work(&HashSet::from(["writer".into()]), &saved);
    recovered.apply_budgets(&ProjectBudgets::default());
    assert_eq!(recovered.resources("book", Some(budget())).cpu_ms, None);
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
    assert!(recovered.prepare_work("editor", Some("book"), Some(budget())).is_err());
    fs::write(members, "").unwrap();
    recovered.apply_budgets(&ProjectBudgets::default());
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "max 100000\n");
    assert_eq!(recovered.resources("book", None).cpu_ms, Some(5));
    assert_eq!(
        recovered.prepare_work("writer", Some("book"), Some(budget())).unwrap(),
        Some(leaf)
    );
    assert!(recovered.retired("writer"));
}

#[test]
fn project_budgets_restart_does_not_count_a_new_harness_as_a_surviving_process() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let leaf = before.prepare_work("writer", None, None).unwrap().unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    let known = std::collections::HashSet::from(["writer".into()]);
    let mut recovered = manager(root.path());
    recovered.recover_work(&known, &saved);
    assert!(recovered.retired("writer"));
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    assert_eq!(recovered.prepare_work("writer", None, None).unwrap(), Some(leaf));
    assert!(!recovered.retired("writer"));
}

#[test]
fn project_budgets_restart_does_not_end_an_unrecorded_action_in_a_replaced_project_group() {
    replacement_after_absence(false, None);
}

#[test]
fn project_budgets_restart_refuses_a_reused_directory_identity_after_the_group_disappears() {
    replacement_after_absence(true, None);
}

#[test]
fn project_budgets_restart_refuses_reuse_after_an_interrupted_absence_write() {
    replacement_after_absence(true, Some("ABORT,'full'"));
}

#[test]
fn project_budgets_restart_refuses_reuse_after_an_ignored_absence_write() {
    replacement_after_absence(true, Some("IGNORE"));
}

fn replacement_after_absence(reuse: bool, failure: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    fixture(root.path(), "book");
    let leaf = before
        .prepare_work("writer", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    let path = root.path().join("store.sqlite");
    let store = crate::store::Store::open(&path, 1).unwrap();
    store
        .save_group("writer", before.saved_group("writer").as_ref())
        .unwrap();
    drop(before);
    let known = std::collections::HashSet::from(["writer".into()]);
    let absent = root.path().join("absent");
    if reuse {
        fs::rename(&leaf, &absent).unwrap();
    } else {
        fs::remove_dir(&leaf).unwrap();
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    if let Some(failure) = failure {
        db.execute_batch(&format!(
            "CREATE TRIGGER refuse_absence BEFORE INSERT ON meta WHEN NEW.key='process_group:writer'
             BEGIN SELECT RAISE({failure}); END;"
        ))
        .unwrap();
    }
    let mut idle = manager(root.path());
    let inspection = store.recover_groups(|saved| idle.recover_work(&known, saved));
    assert_eq!(inspection.is_err(), failure.is_some());
    db.execute_batch("DROP TRIGGER IF EXISTS refuse_absence").unwrap();
    drop(db);
    drop(store);
    drop(idle);
    let store = crate::store::Store::open(&path, 2).unwrap();
    let saved = store.saved_groups().unwrap();
    assert!(saved.contains_key("writer"));
    if reuse {
        fs::rename(&absent, &leaf).unwrap();
    }
    let replaced = leaf.join("project-action");
    fs::create_dir_all(&replaced).unwrap();
    fs::write(replaced.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(replaced.join("cgroup.kill"), "").unwrap();
    let mut next = manager(root.path());
    store.recover_groups(|saved| next.recover_work(&known, saved)).unwrap();
    assert!(next.leaf_dir("writer").is_none());
    assert!(next.prepare_work("writer", Some("book"), Some(budget())).is_err());
    assert_eq!(fs::read(replaced.join("cgroup.kill")).unwrap(), b"");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER skip_marker BEFORE UPDATE ON meta WHEN NEW.key='process_group:writer'
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    let mut later = manager(root.path());
    assert!(store.recover_groups(|saved| later.recover_work(&known, saved)).is_err());
    assert!(later.leaf_dir("writer").is_none());
    let earlier = later.retirement("writer", None, &[]);
    if failure.is_some() {
        assert!(matches!(earlier, EarlierWork::Unverified));
    } else {
        assert!(matches!(earlier, EarlierWork::Empty));
    }
    assert!(later.thread_dir("writer").is_none());
    assert!(!later.project_action_idle("writer"));
    assert!(later.project_action_running("writer"));
    assert!(later.prepare_work("writer", Some("trip"), Some(budget())).is_err());
    assert_eq!(fs::read(replaced.join("cgroup.kill")).unwrap(), b"");
    db.execute_batch("DROP TRIGGER skip_marker").unwrap();
    let mut final_check = manager(root.path());
    store
        .recover_groups(|saved| final_check.recover_work(&known, saved))
        .unwrap();
    assert!(final_check.thread_dir("writer").is_none());
    let mut unknown = manager(root.path());
    unknown.recover_work(&known, &HashMap::new());
    assert_eq!(fs::read_to_string(replaced.join("cgroup.kill")).unwrap(), "");
}

#[test]
fn project_budgets_restart_guards_the_whole_batch_before_inspection_until_every_write_commits() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.sqlite");
    let store = crate::store::Store::open(&path, 1).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let mut before = manager(root.path());
    fixture(root.path(), "book");
    let known = HashSet::from(["writer".to_owned(), "reader".to_owned()]);
    for id in &known {
        let leaf = before.prepare_work(id, Some("book"), Some(budget())).unwrap().unwrap();
        fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
        store.save_group(id, before.saved_group(id).as_ref()).unwrap();
    }
    let marked = || {
        db.query_row(
            "SELECT count(*) FROM meta WHERE key GLOB 'process_group:*' AND json_extract(value,'$.recovering')=1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    db.execute_batch(
        "CREATE TRIGGER skip_marker BEFORE UPDATE ON meta WHEN NEW.key='process_group:writer'
         BEGIN SELECT RAISE(IGNORE); END;
         CREATE TRIGGER skip_replacement BEFORE INSERT ON meta WHEN NEW.key='process_group:writer'
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    assert!(store.recover_groups(|_| panic!("Inspected an unmarked group")).is_err());
    assert_eq!(marked(), 0);
    db.execute_batch("DROP TRIGGER skip_replacement").unwrap();
    let mut recovered = manager(root.path());
    assert!(
        store
            .recover_groups(|saved| {
                assert_eq!(marked(), 2);
                recovered.recover_work(&known, saved)
            })
            .is_err()
    );
    assert!(known.iter().all(|id| recovered.leaf_dir(id).is_some()));
    assert_eq!(marked(), 0);
    db.execute_batch("DROP TRIGGER skip_marker").unwrap();
    let mut clean = manager(root.path());
    store
        .recover_groups(|saved| {
            assert_eq!(marked(), 2);
            clean.recover_work(&known, saved)
        })
        .unwrap();
    assert_eq!(marked(), 0);
    assert!(known.iter().all(|id| clean.leaf_dir(id).is_some()));
    db.execute_batch(
        "CREATE TRIGGER fail_last BEFORE INSERT ON meta WHEN NEW.key GLOB 'process_group:*'
         AND (SELECT count(*) FROM meta WHERE key GLOB 'process_group:*' AND json_extract(value,'$.recovering')=1)=1
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let mut interrupted = manager(root.path());
    assert!(
        store
            .recover_groups(|saved| interrupted.recover_work(&known, saved))
            .is_err()
    );
    assert_eq!(marked(), 2);
    db.execute_batch("DROP TRIGGER fail_last").unwrap();
    drop(store);
    let store = crate::store::Store::open(&path, 2).unwrap();
    let mut later = manager(root.path());
    store.recover_groups(|saved| later.recover_work(&known, saved)).unwrap();
    assert!(known.iter().all(|id| later.leaf_dir(id).is_none()));
    assert_eq!(marked(), 0);
    for id in &known {
        assert_eq!(
            later.prepare_work(id, Some("book"), Some(budget())).unwrap(),
            Some(root.path().join("threads/.projects/book").join(id))
        );
        store.save_group(id, later.saved_group(id).as_ref()).unwrap();
    }
    let mut fresh = manager(root.path());
    store.recover_groups(|saved| fresh.recover_work(&known, saved)).unwrap();
    assert!(known.iter().all(|id| fresh.leaf_dir(id).is_some()));
}

fn moved_worker(program: &str) -> (CgroupManager, std::process::Child, impl FnMut() -> u32 + use<>) {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;

    let mut groups = CgroupManager::disabled();
    groups.prepare_work("review", Some("book"), None).unwrap();
    let mut harness = Command::new("python3")
        .args(["-I", "-c", program])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let root = harness.id();
    groups.record_fallback_process("review", root, sys::start_time(root).unwrap());
    let mut output = BufReader::new(harness.stdout.take().unwrap()).lines();
    (groups, harness, move || {
        output.next().unwrap().unwrap().parse::<u32>().unwrap()
    })
}

fn worker_owner(pid: u32) -> ProcessOwners {
    ProcessOwners {
        commands: HashMap::from([((pid, sys::start_time(pid).unwrap()), (1, None))]),
        ..Default::default()
    }
}

fn inspect_workers(groups: &CgroupManager, project: &str) -> Vec<crowbar_protocol::lever::ActivityProcess> {
    let scan = Inspection {
        groups: groups.clone(),
        owners: HashMap::new(),
    };
    let mut rows = [row("review", project)];
    scan.measure(&mut rows);
    let [row] = rows;
    row.processes
}

fn reap_workers(workers: &[u32], keep: &[u32]) {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(5);
    while workers.iter().any(|&pid| !sys::pid_is_dead(pid)) {
        sys::reap_orphans(keep);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn project_budgets_keep_a_held_childs_verified_origin_after_its_parent_exits() {
    use std::time::Instant;

    if !sys::in_reaper_test() {
        return;
    }
    let program = r#"import os, subprocess, sys
worker = os.fork()
if worker == 0:
    print(os.getpid(), flush=True)
    input()
    child = subprocess.Popen(["sleep", "30"])
    print(child.pid, flush=True)
    child.wait()
os.waitpid(worker, 0)
"#;
    let (mut groups, mut harness, mut read_pid) = moved_worker(program);
    let earlier = read_pid();
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(earlier)));
    writeln!(harness.stdin.as_mut().unwrap()).unwrap();
    let child = read_pid();
    let id = (child, sys::start_time(child).unwrap());
    sys::REFUSE_SIGNALS_TO.set(Some(child));
    let mut pending = {
        let _pass = sys::cleanup_pass();
        groups.kill_thread_group("review", &[])
    };
    while let Some(tree) = pending.pop() {
        std::thread::sleep(tree.next.saturating_duration_since(Instant::now()));
        let _pass = sys::cleanup_pass();
        pending.extend(groups.kill_fallback_tree(tree, &[]));
    }
    harness.wait().unwrap();
    reap_workers(&[earlier], &[child]);
    groups.forget_reaped_groups();
    let saved = groups.process_project("review", id, None);
    let processes = inspect_workers(&groups, "trip");
    sys::REFUSE_SIGNALS_TO.set(None);
    sys::signal_pid(child, libc::SIGKILL);
    reap_workers(&[child], &[]);
    let process = processes.iter().find(|p| p.pid == child).unwrap();
    assert_eq!(saved.project(), Some("book"));
    assert_eq!(
        process.project.as_deref(),
        saved.project(),
        "the group overrode the held child's verified project"
    );
}

#[test]
fn project_budgets_an_incomplete_move_scan_never_assigns_old_work_to_the_new_project() {
    use rustix::process::{Resource, getrlimit, setrlimit};
    use std::os::fd::AsRawFd;

    if !sys::in_reaper_test() {
        return;
    }
    #[derive(Clone, Copy, Debug)]
    enum At {
        Scan,
        Refresh,
        Confirm,
        Membership,
        Assignment,
    }
    for at in [At::Scan, At::Refresh, At::Confirm, At::Membership, At::Assignment] {
        let (mut groups, mut harness, mut read_pid) = moved_worker(
            r#"import subprocess, sys
workers = [subprocess.Popen(["cat"], stdin=subprocess.PIPE) for _ in range(2)]
for worker in workers:
    print(worker.pid, flush=True)
sys.stdin.read()
for worker in workers:
    worker.communicate()
"#,
        );
        let known = read_pid();
        let other = read_pid();
        let owner = worker_owner(known);
        let root = matches!(at, At::Membership).then(|| {
            let root = tempfile::tempdir().unwrap();
            groups = manager(root.path());
            let mut log = Log::open(root.path().join("lever.log")).unwrap();
            groups.note_spawn_placement_failed("review", &io::Error::other("unavailable"), &mut log);
            groups.prepare_work("review", Some("book"), None).unwrap();
            groups.record_fallback_process("review", harness.id(), sys::start_time(harness.id()).unwrap());
            root
        });
        let saved = getrlimit(Resource::Nofile);
        let mut limited = saved;
        let one = fs::File::open("/proc/self").unwrap();
        limited.current = Some(u64::try_from(one.as_raw_fd()).unwrap() + 1);
        let pass = sys::cleanup_pass();
        if matches!(at, At::Refresh) {
            assert!(sys::descendants(harness.id()).contains(&known));
            limited.current = Some(0);
        }
        if let Some(root) = &root {
            let path = root.path().to_owned();
            sys::AFTER_HARNESS_SCAN.set(Some(Box::new(move || {
                fs::rename(path.join("threads"), path.join("unavailable")).unwrap();
            })));
        } else if matches!(at, At::Confirm) {
            limited.current = Some(0);
            sys::AFTER_HARNESS_SCAN.set(Some(Box::new(move || {
                setrlimit(Resource::Nofile, limited).unwrap();
            })));
        } else if !matches!(at, At::Assignment) {
            setrlimit(Resource::Nofile, limited).unwrap();
        }
        drop(one);
        let replace = groups.needs_new_group("review", Some("trip"), || {
            if matches!(at, At::Assignment) {
                limited.current = Some(0);
                setrlimit(Resource::Nofile, limited).unwrap();
            }
            owner
        });
        setrlimit(Resource::Nofile, saved).unwrap();
        drop(pass);
        if let Some(root) = &root {
            fs::rename(root.path().join("unavailable"), root.path().join("threads")).unwrap();
        }
        let before_retry = groups.placed_project("review").map(str::to_owned);
        assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(known)));
        assert_eq!(groups.placed_project("review"), Some("trip"));
        let after = inspect_workers(&groups, "trip");
        drop(harness.stdin.take());
        assert!(harness.wait().unwrap().success());
        for pid in [harness.id(), known, other] {
            let process = after.iter().find(|p| p.pid == pid).unwrap();
            assert!(
                process.project.as_deref() == Some("book") && !process.project_unknown,
                "earlier process {pid} was relabelled, at={at:?} replace={replace}, {after:?}"
            );
        }
        assert!(replace, "incomplete at {at:?}");
        assert_eq!(before_retry.as_deref(), Some("book"));
    }
}

#[test]
fn project_budgets_refresh_a_cached_launcher_before_moving_without_child_lists() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    cached_move(false);
}

#[test]
fn project_budgets_refresh_a_cached_launcher_when_a_task_list_cannot_open() {
    if !sys::in_reaper_test() {
        return;
    }
    cached_move(true);
}

fn cached_move(limit_files: bool) {
    use rustix::process::{Resource, getrlimit, setrlimit};
    use std::os::fd::AsRawFd;
    let (mut groups, mut harness, mut read_pid) = moved_worker(
        r#"import subprocess, sys
input()
worker = subprocess.Popen(["cat"], stdin=subprocess.PIPE)
print(worker.pid, flush=True)
sys.stdin.read()
worker.communicate()
"#,
    );
    sys::take_process_scans_for_test();
    let pass = sys::cleanup_pass();
    assert!(sys::descendants(harness.id()).is_empty());
    writeln!(harness.stdin.as_mut().unwrap()).unwrap();
    let earlier = read_pid();
    let saved = getrlimit(Resource::Nofile);
    if limit_files {
        let one = fs::File::open("/proc/self").unwrap();
        let mut limited = saved;
        limited.current = Some(u64::try_from(one.as_raw_fd()).unwrap() + 1);
        setrlimit(Resource::Nofile, limited).unwrap();
    }
    let retry = groups.needs_new_group("review", Some("trip"), || worker_owner(earlier));
    if limit_files {
        setrlimit(Resource::Nofile, saved).unwrap();
    }
    drop(pass);
    assert_eq!(sys::take_process_scans_for_test(), 1);
    if retry {
        assert_eq!(groups.placed_project("review"), Some("book"));
        assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(earlier)));
    }
    let snapshot = inspect_workers(&groups, "trip");
    drop(harness.stdin.take());
    assert!(harness.wait().unwrap().success());
    assert_eq!(groups.placed_project("review"), Some("trip"));
    let worker = snapshot.iter().find(|p| p.pid == earlier).unwrap();
    assert_eq!(worker.project.as_deref(), Some("book"), "{snapshot:?}");
}

#[test]
fn project_budgets_follow_the_children_of_a_worker_after_a_move() {
    follow_worker_after_move(false);
}

#[test]
fn project_budgets_follow_a_command_that_changes_process_group_before_forking_after_a_move() {
    follow_worker_after_move(true);
}

fn follow_worker_after_move(change_group: bool) {
    if !sys::in_reaper_test() {
        return;
    }
    let program = r#"import subprocess, sys
worker = subprocess.Popen([sys.executable, "-I", "-c", """
import os, subprocess
if input() == "move":
    os.setpgid(0, 0)
child = subprocess.Popen(["cat"], stdin=subprocess.PIPE)
print(child.pid, flush=True)
input()
child.communicate()
"""], stdin=subprocess.PIPE)
print(worker.pid, flush=True)
worker.stdin.write((input() + "\n").encode())
worker.stdin.flush()
input()
fresh = subprocess.Popen(["cat"], stdin=subprocess.PIPE)
print(fresh.pid, flush=True)
sys.stdin.read()
worker.communicate(b"exit\n")
fresh.communicate()
"#;
    let (mut groups, mut harness, mut read_pid) = moved_worker(program);
    let root = harness.id();
    let earlier = read_pid();
    let delayed = Inspection {
        groups: groups.clone(),
        owners: HashMap::new(),
    };
    assert!(delayed.placements().current());
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(earlier)));
    let mut input = harness.stdin.take().unwrap();
    writeln!(input, "{}", if change_group { "move" } else { "fork" }).unwrap();
    let late = read_pid();
    writeln!(input).unwrap();
    let fresh = read_pid();
    let mut stale = [row("review", "book")];
    delayed.measure(&mut stale);
    let mut snapshots = Vec::new();
    for project in ["trip", "notes"] {
        assert!(!groups.needs_new_group("review", Some(project), || worker_owner(earlier)));
        let scan = Inspection {
            groups: groups.clone(),
            owners: HashMap::from([("review".into(), worker_owner(earlier))]),
        };
        let mut rows = [row("review", project)];
        scan.measure(&mut rows);
        let [row] = rows;
        snapshots.push(row.processes);
    }
    drop(input);
    assert!(harness.wait().unwrap().success());
    assert!(!delayed.placements().current());
    assert!(stale[0].processes.is_empty(), "{stale:?}");
    for snapshot in snapshots {
        for (pid, project) in [(root, "book"), (earlier, "book"), (late, "book"), (fresh, "trip")] {
            let mut matching = snapshot.iter().filter(|p| p.pid == pid);
            let process = matching
                .next()
                .unwrap_or_else(|| panic!("missing worker {pid} in {snapshot:?}"));
            assert!(matching.next().is_none());
            if pid == earlier {
                assert_eq!((process.role, process.turn), (ProcessRole::Command, Some(1)));
            }
            assert_eq!(
                process.project.as_deref(),
                Some(project),
                "worker {pid} in {snapshot:?}"
            );
        }
    }
}

#[test]
fn project_budgets_keep_a_verified_origin_when_an_earlier_worker_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let program = r#"import os, subprocess, sys
source, owner = os.pipe()
worker = os.fork()
if worker == 0:
    print(os.getpid(), flush=True)
    for i in range(2):
        input()
        child = subprocess.Popen(["cat"], stdin=source)
        print(child.pid, flush=True)
    os._exit(0)
os.waitpid(worker, 0)
fresh = subprocess.Popen(["cat"], stdin=source)
print(fresh.pid, flush=True)
sys.stdin.read()
os.close(owner)
fresh.wait()
"#;
    let (mut groups, mut harness, mut read_pid) = moved_worker(program);
    let root = harness.id();
    let earlier = read_pid();
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(earlier)));
    let mut input = harness.stdin.take().unwrap();
    writeln!(input).unwrap();
    let known = read_pid();
    let before = inspect_workers(&groups, "trip");
    writeln!(input).unwrap();
    let unknown = read_pid();
    let fresh = read_pid();
    let adopted = inspect_workers(&groups, "trip");
    assert!(!groups.needs_new_group("review", Some("notes"), ProcessOwners::default));
    let next = inspect_workers(&groups, "notes");
    drop(input);
    assert!(harness.wait().unwrap().success());
    reap_workers(&[known, unknown], &[]);
    for pid in [root, earlier, known] {
        assert_eq!(
            before.iter().find(|p| p.pid == pid).unwrap().project.as_deref(),
            Some("book")
        );
    }
    for snapshot in [adopted, next] {
        assert!(!snapshot.iter().any(|p| p.pid == earlier));
        for (pid, project) in [
            (root, Some("book")),
            (known, Some("book")),
            (fresh, Some("trip")),
            (unknown, None),
        ] {
            let process = snapshot.iter().find(|p| p.pid == pid).unwrap();
            assert_eq!(process.project.as_deref(), project, "worker {pid} in {snapshot:?}");
            assert_eq!(process.project_unknown, pid == unknown);
        }
    }
}

#[test]
fn project_budgets_keep_the_verified_worker_as_an_adopted_childs_session_leader() {
    if !sys::in_reaper_test() {
        return;
    }
    let program = r#"import os, subprocess, sys
worker = os.fork()
if worker == 0:
    os.setsid()
    source, owner = os.pipe()
    print(os.getpid(), flush=True)
    for _ in range(2):
        input()
        launcher = os.fork()
        if launcher == 0:
            child = subprocess.Popen(["cat"], stdin=source)
            print(child.pid, flush=True)
            os._exit(0)
        os.waitpid(launcher, 0)
        print(os.getpid(), flush=True)
    sys.stdin.read()
    os._exit(0)
os.waitpid(worker, 0)
"#;
    let (mut groups, mut harness, mut read_pid) = moved_worker(program);
    let worker = read_pid();
    let mut input = harness.stdin.take().unwrap();
    let mut adopted = Vec::new();
    for project in ["trip", "notes"] {
        assert!(!groups.needs_new_group("review", Some(project), || {
            if project == "trip" {
                worker_owner(worker)
            } else {
                ProcessOwners::default()
            }
        }));
        writeln!(input).unwrap();
        let child = read_pid();
        assert_eq!(read_pid(), worker);
        let processes = inspect_workers(&groups, project);
        adopted.push((child, processes));
    }
    drop(input);
    assert!(harness.wait().unwrap().success());
    for (pid, processes) in adopted {
        reap_workers(&[pid], &[]);
        let child = processes.iter().find(|p| p.pid == pid).unwrap();
        assert_eq!(child.project.as_deref(), Some("book"), "{child:?}");
    }
}

#[test]
fn project_budgets_keep_the_original_owner_of_a_reused_fallback_session() {
    use std::os::unix::process::CommandExt;
    if !sys::in_reaper_test() {
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    for (thread, project) in [("editor", "book"), ("planner", "trip")] {
        fixture(root.path(), project);
        groups.prepare_work(thread, Some(project), Some(budget())).unwrap();
    }
    groups.placement_disabled = true;
    groups.prepare_work("review", Some("book"), Some(budget())).unwrap();
    let mut children = Vec::new();
    let mut launches = Vec::new();
    for (project, next) in [(Some("book"), Some("trip")), (Some("trip"), None), (None, Some("book"))] {
        let child = Command::new("/bin/sh")
            .args(["-c", "read line"])
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id();
        children.push(child);
        groups.record_fallback_process("review", pid, crate::sys::start_time(pid).unwrap());
        launches.push((pid, project));
        assert!(!groups.needs_new_group("review", next, ProcessOwners::default));
        assert_eq!(groups.placed_project("review"), next);
        assert!(groups.prepare_work("review", next, Some(budget())).unwrap().is_none());
        let scan = Inspection {
            groups: groups.clone(),
            owners: HashMap::new(),
        };
        let mut rows = [row("review", "book")];
        rows[0].project = next.map(str::to_owned);
        scan.measure(&mut rows);
        assert_eq!(rows[0].processes.len(), launches.len());
        for &(pid, owner) in &launches {
            let process = rows[0].processes.iter().find(|p| p.pid == pid).unwrap();
            assert_eq!(process.project.as_deref(), owner);
            assert!(!process.project_unknown);
        }
        for id in ["book", "trip"] {
            let report = groups.resources(id, Some(budget()));
            assert_eq!((report.cpu_ms, report.memory_applied), (None, None));
        }
    }
    for mut child in children {
        drop(child.stdin.take());
        child.wait().unwrap();
    }
    groups.prune_fallback_groups("review", &[]);
    assert_eq!(groups.resources("book", Some(budget())).cpu_ms, Some(5));
    assert_eq!(groups.resources("trip", Some(budget())).cpu_ms, Some(5));
}

#[test]
fn project_budgets_do_not_charge_a_later_prompt_to_the_launchers_project() {
    prompt_through_helper(&["client", "daemon"], &[]);
}

#[test]
fn project_budgets_keep_a_terminal_helpers_new_commands_with_the_new_project() {
    let helper = &["opencode-pty", "daemon", "--runtime-dir"];
    prompt_through_helper(helper, helper);
}

#[test]
fn project_budgets_do_not_charge_an_on_demand_server_to_the_adapters_project() {
    prompt_through_helper(&["crowbar-lever", "mcp-server"], &[]);
}

fn prompt_through_helper(launcher: &[&str], terminal: &'static [&'static str]) {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    if !sys::in_reaper_test() {
        return;
    }

    let mut groups = CgroupManager::disabled();
    groups.prepare_work("review", Some("book"), None).unwrap();
    let program = r#"import os, subprocess, sys
print(os.getpid(), flush=True)
worker = subprocess.Popen(["python3", "-I", "-c", """
import subprocess
input()
child = subprocess.Popen(["cat"], stdin=subprocess.PIPE)
print(child.pid, flush=True)
input()
child.communicate()
"""], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
print(worker.pid, flush=True)
input()
worker.stdin.write(b"fork\n")
worker.stdin.flush()
print(int(worker.stdout.readline()), flush=True)
job = subprocess.Popen(["cat"], stdin=subprocess.PIPE)
print(job.pid, flush=True)
sys.stdin.read()
job.communicate()
worker.communicate(b"exit\n")
"#;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(launcher[1]), program).unwrap();
    let mut wrapper = Command::new("python3")
        .args([
            "-I",
            "-c",
            "import subprocess, sys; sys.exit(subprocess.call(sys.argv[1:], executable=sys.executable))",
        ])
        .args(launcher)
        .current_dir(dir.path())
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let root = wrapper.id();
    let harness = (root, sys::start_time(root).unwrap());
    groups.record_fallback_process("review", root, harness.1);
    let mut output = BufReader::new(wrapper.stdout.take().unwrap()).lines();
    let mut read_pid = || output.next().unwrap().unwrap().parse::<u32>().unwrap();
    let client = read_pid();
    let worker = read_pid();
    assert_ne!(client, root);
    let began = sys::start_time(client).unwrap() + 1;
    while sys::boot_ticks() < began {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!groups.needs_new_group("review", Some("trip"), || ProcessOwners {
        harness: Some(harness),
        terminal,
        first_prompt: Some(began),
        commands: worker_owner(worker).commands,
    }));
    writeln!(wrapper.stdin.as_mut().unwrap()).unwrap();
    let late = read_pid();
    let job = read_pid();
    let owners = crate::cgroup::ProcessOwners {
        harness: Some(harness),
        terminal,
        first_prompt: Some(began),
        commands: if launcher[1] == sys::MCP_SERVER_ARG {
            HashMap::new()
        } else {
            HashMap::from([((job, sys::start_time(job).unwrap()), (2, None))])
        },
    };
    let scan = Inspection {
        groups,
        owners: HashMap::from([("review".to_string(), owners)]),
    };
    let mut rows = [row("review", "trip")];
    scan.measure(&mut rows);
    assert!(wrapper.wait().unwrap().success());
    for pid in [client, worker, late] {
        let previous = rows[0].processes.iter().find(|p| p.pid == pid).unwrap();
        assert_eq!(previous.project.as_deref(), Some("book"), "{previous:?}");
    }
    let process = rows[0].processes.iter().find(|p| p.pid == job).unwrap();
    if launcher[1] == sys::MCP_SERVER_ARG {
        assert_eq!(process.role, ProcessRole::McpServer);
        assert_eq!(process.turn, None);
    } else {
        assert_eq!(process.turn, Some(2));
    }
    assert_eq!(process.project_unknown, terminal.is_empty(), "{process:?}");
    if terminal.is_empty() {
        assert_eq!(process.project, None);
    } else {
        assert_eq!(process.project.as_deref(), Some("trip"));
        let helper = rows[0].processes.iter().find(|p| p.pid == client).unwrap();
        assert_eq!(helper.role, ProcessRole::Bridge);
    }
}

#[test]
fn project_budgets_restart_allows_an_absent_leaf_after_a_sibling_recreates_the_project() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let book = fixture(root.path(), "book");
    let known = HashSet::from([String::from("writer"), String::from("reader")]);
    let mut saved = HashMap::new();
    for thread in &known {
        before.prepare_work(thread, Some("book"), Some(budget())).unwrap();
        saved.insert(thread.clone(), before.saved_group(thread).unwrap());
    }
    drop(before);
    fs::rename(book.parent().unwrap(), root.path().join("before-reboot")).unwrap();
    let mut first = manager(root.path());
    let writer = saved["writer"].clone();
    let updates = first.recover_work(&known, &saved);
    assert_eq!(updates.len(), 2);
    for (id, group) in updates {
        saved.insert(id, group.unwrap());
    }
    let new_book = fixture(root.path(), "book");
    let reader = first
        .prepare_work("reader", Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    saved.insert("reader".into(), first.saved_group("reader").unwrap());
    for dir in [&reader, &new_book] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    drop(first);

    let mut next = manager(root.path());
    assert!(next.recover_work(&known, &saved).is_empty());
    assert_eq!(next.leaf_dir("reader"), Some(reader));
    assert_eq!(
        next.prepare_work("writer", Some("book"), Some(budget())).unwrap(),
        Some(new_book.join("writer"))
    );
    assert!(next.project_action_idle("writer"));
    assert!(next.retired("reader"));
    drop(next);

    let replacement = new_book.join("writer");
    fs::remove_dir(&replacement).unwrap();
    fs::rename(root.path().join("before-reboot/book/writer"), &replacement).unwrap();
    let action = replacement.join("project-action");
    fs::create_dir(&action).unwrap();
    for dir in [&replacement, &action] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
    }
    saved.insert("writer".into(), writer);
    let mut guarded = manager(root.path());
    let updates = guarded.recover_work(&known, &saved);
    assert!(matches!(updates.as_slice(), [(owner, Some(_))] if owner == "writer"));
    assert!(guarded.leaf_dir("writer").is_none());
    assert!(guarded.prepare_work("writer", Some("book"), Some(budget())).is_err());
    assert_eq!(fs::read(replacement.join("cgroup.kill")).unwrap(), b"");
    assert_eq!(fs::read(action.join("cgroup.kill")).unwrap(), b"");
}

#[test]
fn project_budgets_a_failed_session_placement_still_distinguishes_the_new_fallback() {
    use std::os::unix::process::CommandExt;
    if !sys::in_reaper_test() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let mut log = Log::open(root.path().join("fallback.log")).unwrap();
    let thread = "writer";
    let leaf = groups.prepare_work(thread, None, None).unwrap().unwrap();
    let child = || {
        Command::new("cat")
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let mut old = child();
    let mut new = child();
    fs::write(leaf.join("cgroup.procs"), format!("{}\n", old.id())).unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
    groups.retire(thread, None);
    let session = groups.separate_session(thread).unwrap().unwrap();
    groups.note_spawn_placement_failed(thread, &io::Error::other("unavailable"), &mut log);
    groups.record_fallback_process(thread, new.id(), crate::sys::start_time(new.id()).unwrap());
    assert!(!session.exists());
    assert_eq!(groups.retirement(thread, None, &[]).confirmed().unwrap().1, Some(1));
    let scanned = groups.session_child_pids(thread, new.id(), &[]);
    drop(old.stdin.take());
    old.wait().unwrap();
    fs::write(leaf.join("cgroup.procs"), "").unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    groups.prune_fallback_groups(thread, &[]);
    groups.clear_unreserved_retirement(thread);
    let blocked = groups.session_has_other_work(thread);
    let helpers = groups.helper_dir(thread);
    assert!(groups.retirement(thread, None, &[]).confirmed().is_none());
    drop(new.stdin.take());
    new.wait().unwrap();
    assert!(!blocked, "the earlier group has emptied");
    assert!(scanned.is_empty());
    assert_eq!(helpers.unwrap(), None);
}

#[test]
fn project_budgets_a_second_restart_preserves_older_workers_under_the_same_limit() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let project = fixture(root.path(), "book");
    let thread = "editor";
    let leaf = groups
        .prepare_work(thread, Some("book"), Some(budget()))
        .unwrap()
        .unwrap();
    fs::write(leaf.join("cgroup.procs"), "").unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
    groups.retire(thread, None);
    let earlier = groups.separate_session(thread).unwrap().unwrap();
    let mut worker = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    fs::write(earlier.join("cgroup.procs"), format!("{}\n", worker.id())).unwrap();
    fs::write(earlier.join("cgroup.events"), "populated 1\n").unwrap();
    let saved = HashMap::from([(thread.into(), groups.saved_group(thread).unwrap())]);
    let mut recovered = manager(root.path());
    assert!(
        recovered
            .recover_work(&HashSet::from([thread.into()]), &saved)
            .is_empty()
    );
    assert_eq!(
        recovered
            .prepare_work(thread, Some("book"), Some(budget()))
            .unwrap()
            .as_ref(),
        Some(&leaf)
    );
    let session = recovered.separate_session(thread).unwrap().unwrap();
    assert_ne!(session, earlier);
    assert_eq!(session.parent(), Some(leaf.as_path()));
    assert_eq!(recovered.thread_id_for_pid(worker.id()).as_deref(), Some(thread));
    assert_eq!(recovered.retirement(thread, None, &[]).confirmed().unwrap().1, Some(1));
    assert!(recovered.session_has_other_work(thread));
    assert_eq!(fs::read_to_string(project.join("cpu.max")).unwrap(), "50000 100000\n");
    drop(worker.stdin.take());
    worker.wait().unwrap();
    fs::write(earlier.join("cgroup.procs"), "").unwrap();
    fs::write(earlier.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    recovered.prune_fallback_groups(thread, &[]);
    assert_eq!(recovered.helper_dir(thread).unwrap().as_ref(), Some(&session));
    assert!(!recovered.session_has_other_work(thread));
    fs::rename(&session, leaf.join("aside")).unwrap();
    fs::create_dir(&session).unwrap();
    assert!(recovered.helper_dir(thread).is_err());
    assert!(recovered.session_has_other_work(thread));
}

#[test]
fn project_budgets_restart_falls_back_for_only_the_recorded_actions() {
    use std::os::unix::process::ExitStatusExt;
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let thread = before.prepare_work("writer", Some("book"), None).unwrap().unwrap();
    let nested = thread.join("project-action");
    fs::create_dir(&nested).unwrap();
    let action = before.action_dir("book", None, "a-run", None, None).unwrap();
    let run = action.owner.path.clone();
    let saved = HashMap::from([
        ("writer".into(), before.saved_group("writer").unwrap()),
        ("a-run".into(), before.saved_group("a-run").unwrap()),
    ]);
    let spawn = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let mut sibling = spawn();
    let mut first = spawn();
    let mut second = spawn();
    for (dir, worker) in [(&thread, &sibling), (&nested, &first), (&run, &second)] {
        fs::write(dir.join("cgroup.procs"), worker.id().to_string()).unwrap();
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    fs::write(project.join("cgroup.events"), "populated 1\n").unwrap();
    drop(action);
    let mut recovered = manager(root.path());
    recovered.recover_work(&["writer".to_owned()].into(), &saved);
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline && (first.try_wait().unwrap().is_none() || second.try_wait().unwrap().is_none()) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let signals = [first.wait().unwrap().signal(), second.wait().unwrap().signal()];
    let spared = sibling.try_wait().unwrap().is_none();
    sibling.wait().unwrap();
    assert!(spared);
    assert_eq!(signals, [Some(libc::SIGKILL); 2]);
}

#[test]
fn project_budgets_restart_retries_an_action_only_while_the_same_group_is_occupied() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let thread = before.prepare_work("writer", Some("book"), None).unwrap().unwrap();
    let nested = thread.join("project-action");
    fs::create_dir(&nested).unwrap();
    let action = before.action_dir("book", None, "a-run", None, None).unwrap();
    let run = action.owner.path.clone();
    let saved = HashMap::from([
        ("writer".into(), before.saved_group("writer").unwrap()),
        ("a-run".into(), before.saved_group("a-run").unwrap()),
    ]);
    for dir in [&nested, &thread, &run, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    drop(action);
    let mut recovered = manager(root.path());
    recovered.recover_work(&["writer".to_owned()].into(), &saved);
    let next = recovered
        .next_fallback_check()
        .expect("retry unresolved action cleanup");
    let old = project.join("a-original");
    fs::rename(&run, &old).unwrap();
    fs::create_dir(&run).unwrap();
    for dir in [&nested, &old, &run] {
        fs::write(dir.join("cgroup.kill"), "").unwrap();
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    std::thread::sleep(next.saturating_duration_since(Instant::now()));
    recovered.retry_fallback_kills(|_| Vec::new());
    if let Some(next) = recovered.next_fallback_check() {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        recovered.retry_fallback_kills(|_| Vec::new());
    }
    assert_eq!(fs::read_to_string(nested.join("cgroup.kill")).unwrap(), "1\n");
    for dir in [&old, &run] {
        assert!(fs::read(dir.join("cgroup.kill")).unwrap().is_empty());
    }
    assert!(recovered.next_fallback_check().is_none());
}

#[test]
fn project_budgets_restart_ends_the_retry_before_reusing_an_empty_action_group() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    let project = fixture(root.path(), "book");
    let thread = before.prepare_work("writer", Some("book"), None).unwrap().unwrap();
    let nested = thread.join("project-action");
    fs::create_dir(&nested).unwrap();
    for dir in [&nested, &thread, &project] {
        fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
    }
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    let mut recovered = manager(root.path());
    recovered.recover_work(&["writer".to_owned()].into(), &saved);
    let next = recovered.next_fallback_check().unwrap();
    assert!(
        recovered
            .action_dir("book", Some("writer"), "a-new", None, None)
            .is_none()
    );
    for dir in [&nested, &thread, &project] {
        fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
    }
    fs::write(nested.join("cgroup.kill"), "").unwrap();
    fs::write(nested.join("cgroup.procs"), "").unwrap();
    let placement = recovered
        .action_dir("book", Some("writer"), "a-new", None, None)
        .unwrap();
    let (_action, _procs) = placement.open().unwrap();
    fs::write(nested.join("cgroup.events"), "populated 1\n").unwrap();
    std::thread::sleep(next.saturating_duration_since(Instant::now()));
    recovered.retry_fallback_kills(|_| Vec::new());
    assert!(fs::read(nested.join("cgroup.kill")).unwrap().is_empty());
    assert!(recovered.next_fallback_check().is_none());
}

#[test]
fn project_budgets_restart_leaves_an_empty_action_group_ready_for_reuse() {
    let root = tempfile::tempdir().unwrap();
    let mut before = manager(root.path());
    fixture(root.path(), "book");
    let thread = before.prepare_work("writer", Some("book"), None).unwrap().unwrap();
    let nested = thread.join("project-action");
    fs::create_dir(&nested).unwrap();
    for dir in [&nested, &thread] {
        fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
    }
    let saved = HashMap::from([("writer".into(), before.saved_group("writer").unwrap())]);
    let mut recovered = manager(root.path());
    recovered.recover_work(&["writer".to_owned()].into(), &saved);
    assert!(fs::read(nested.join("cgroup.kill")).unwrap().is_empty());
    assert!(recovered.next_fallback_check().is_none());
    let placement = recovered
        .action_dir("book", Some("writer"), "a-new", None, None)
        .unwrap();
    let (_action, _procs) = placement.open().unwrap();
}

#[test]
fn machine_activity_stop_keeps_delivery_on_the_verified_directory() {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let thread = groups.prepare_work("writer", None, None).unwrap().unwrap();
    let other = root.path().join("replacement");
    fs::create_dir(&other).unwrap();
    for dir in [&thread, &other] {
        mark_populated(dir);
    }
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let until = Instant::now() + Duration::from_secs(4);
            while fs::read(thread.join("cgroup.kill")).unwrap().is_empty() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(1));
            }
            renameat_with(CWD, &thread, CWD, &other, RenameFlags::EXCHANGE).unwrap();
            fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
            std::thread::sleep(Duration::from_millis(60));
            fs::write(thread.join("cgroup.events"), "populated 0\n").unwrap();
        });
        groups.kill_thread_group("writer", &[]);
    });
    assert_eq!(fs::read(other.join("cgroup.kill")).unwrap(), b"1\n");
    assert!(fs::read(thread.join("cgroup.kill")).unwrap().is_empty());
}

#[test]
fn machine_activity_an_unreadable_membership_cannot_establish_an_empty_group() {
    let root = tempfile::tempdir().unwrap();
    let thread = root.path();
    let job = thread.join("job");
    fs::create_dir(&job).unwrap();
    fs::write(thread.join("cgroup.procs"), "").unwrap();
    assert!(!crate::cgroup::cgroup_is_empty(thread));
    fs::write(job.join("cgroup.procs"), "").unwrap();
    assert!(crate::cgroup::cgroup_is_empty(thread));
    fs::remove_file(thread.join("cgroup.procs")).unwrap();
    assert!(!crate::cgroup::cgroup_is_empty(thread));
}

#[test]
fn machine_activity_missing_parent_events_preserve_child_population() {
    let root = tempfile::tempdir().unwrap();
    let thread = root.path();
    let job = thread.join("job");
    fs::create_dir(&job).unwrap();
    fs::write(thread.join("cgroup.procs"), "").unwrap();
    fs::write(job.join("cgroup.procs"), "").unwrap();
    fs::write(job.join("cgroup.events"), "populated 1\n").unwrap();
    assert!(!crate::cgroup::cgroup_is_empty(thread));
    assert!(!confirmed_empty(thread));
    fs::remove_file(job.join("cgroup.procs")).unwrap();
    fs::write(job.join("cgroup.events"), "populated 0\n").unwrap();
    assert!(crate::cgroup::cgroup_is_empty(thread));
    assert!(confirmed_empty(thread));
}

#[test]
fn machine_activity_an_empty_session_cannot_explain_an_occupied_thread() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let thread = groups.prepare_work("writer", None, None).unwrap().unwrap();
    fs::write(thread.join("cgroup.procs"), "").unwrap();
    fs::write(thread.join("cgroup.events"), "populated 1\n").unwrap();
    groups.retire("writer", None);
    let session = groups.separate_session("writer").unwrap().unwrap();
    fs::write(session.join("cgroup.events"), "populated 1\n").unwrap();
    assert!(matches!(groups.retirement("writer", None, &[]), EarlierWork::Empty));
    fs::write(session.join("cgroup.events"), "populated 0\n").unwrap();
    assert_eq!(groups.retirement("writer", None, &[]).confirmed().unwrap().1, None);
    fs::write(thread.join("cgroup.events"), "populated 0\n").unwrap();
    assert!(matches!(groups.retirement("writer", None, &[]), EarlierWork::Empty));
}

#[test]
fn project_budgets_keep_readings_on_the_verified_directory() {
    check_project_directory(false);
}

#[test]
fn project_budgets_keep_limits_on_the_verified_directory() {
    check_project_directory(true);
}

fn check_project_directory(applying: bool) {
    use rustix::fs::{CWD, Mode, RenameFlags, mkfifoat, renameat_with};
    let root = tempfile::tempdir().unwrap();
    let book = fixture(root.path(), "book");
    let other = fixture(root.path(), "other");
    fs::write(other.join("memory.current"), "2097152\n").unwrap();
    let mut project = Project::new(Directory::identify(book.clone()).unwrap());
    let mut report = ProjectResources {
        budget: Some(budget()),
        ..Default::default()
    };
    let counter = book.join("cpu.stat");
    fs::remove_file(&counter).unwrap();
    mkfifoat(CWD, &counter, Mode::RUSR | Mode::WUSR).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut first = OpenOptions::new().write(true).open(&counter).unwrap();
            renameat_with(CWD, &book, CWD, &other, RenameFlags::EXCHANGE).unwrap();
            writeln!(first, "usage_usec 5000\nnr_throttled 3").unwrap();
        });
        if applying {
            project.apply(budget());
        } else {
            project.read(&mut report);
        }
    });
    if applying {
        assert_eq!(fs::read_to_string(book.join("cpu.max")).unwrap(), "max 100000\n");
        assert_eq!(fs::read_to_string(book.join("memory.max")).unwrap(), "max\n");
        assert_eq!(fs::read_to_string(other.join("cpu.max")).unwrap(), "50000 100000\n");
        assert_eq!(fs::read_to_string(other.join("memory.max")).unwrap(), "268435456\n");
    } else {
        assert_eq!(report.cpu_ms, Some(5));
        assert_eq!(report.memory_bytes, Some(1048576));
    }
}

#[test]
fn project_budgets_action_launch_keeps_both_controls_on_the_checked_group() {
    check_action_launch(None);
}

#[test]
fn project_budgets_action_launch_checks_the_nested_directory_below_the_owner() {
    check_action_launch(Some("writer"));
}

fn check_action_launch(thread: Option<&str>) {
    use rustix::fs::{CWD, Mode, RenameFlags, mkfifoat, renameat_with};
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let placement = groups
        .action_dir("book", thread, "a-launch", None, Some(budget()))
        .unwrap();
    let dir = match thread {
        Some(id) => book.join(id).join("project-action"),
        None => book.join("a-launch"),
    };
    let other = book.join("other");
    for group in [&dir, &other] {
        fs::create_dir_all(group).unwrap();
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
    }
    let events = dir.join("cgroup.events");
    mkfifoat(CWD, &events, Mode::RUSR | Mode::WUSR).unwrap();
    fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut first = OpenOptions::new().write(true).open(&events).unwrap();
            renameat_with(CWD, &dir, CWD, &other, RenameFlags::EXCHANGE).unwrap();
            fs::remove_file(other.join("cgroup.events")).unwrap();
            fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
            writeln!(first, "populated 0").unwrap();
        });
        if let Ok((mut action, mut members)) = placement.open() {
            members.write_all(b"0\n").unwrap();
            action.finish().unwrap();
        }
    });
    let controls =
        |path: &Path| ["cgroup.procs", "cgroup.kill"].map(|name| fs::read_to_string(path.join(name)).unwrap());
    assert_eq!(controls(&dir), ["", ""]);
    let original = controls(&other);
    assert!(original == ["", ""] || original == ["0\n", "1\n"], "{original:?}");
}

#[test]
fn project_budgets_action_finish_checks_the_group_that_received_the_command() {
    check_action_exit(false);
}

#[test]
fn project_budgets_action_failed_cleanup_keeps_the_copy_of_the_displaced_worker() {
    check_action_exit(true);
}

#[test]
fn project_budgets_remember_successful_action_group_removal_for_each_copy() {
    for thread in [None, Some("writer")] {
        let root = tempfile::tempdir().unwrap();
        let mut groups = manager(root.path());
        let project = fixture(root.path(), "book");
        let placement = groups
            .action_dir("book", thread, "a-test", Some("draft"), None)
            .unwrap();
        let removed = placement.destination.as_ref().unwrap().removed.clone();
        let dir = match thread {
            Some(id) => project.join(id).join("project-action"),
            None => project.join("a-test"),
        };
        fs::create_dir_all(&dir).unwrap();
        let files = ["cgroup.procs", "cgroup.kill", "cgroup.events"];
        for file in files {
            fs::write(
                dir.join(file),
                if file == "cgroup.events" { "populated 0\n" } else { "" },
            )
            .unwrap();
        }
        let (mut action, members) = placement.open().unwrap();
        action.finish().unwrap();
        assert!(!removed.load(Ordering::Acquire));
        for file in files {
            fs::remove_file(dir.join(file)).unwrap();
        }
        drop((members, action, placement));
        assert!(!dir.exists());
        assert!(removed.load(Ordering::Acquire), "{thread:?}");
        assert!(!groups.action_uses_copy("book", "draft"));
    }
}

#[test]
fn project_budgets_standalone_action_keeps_the_copy_of_a_displaced_worker() {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let placement = groups.action_dir("book", None, "a-test", Some("draft"), None).unwrap();
    let group = book.join("a-test");
    let other = book.join("other");
    for dir in [&group, &other] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
        fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
    }
    let (mut action, mut members) = placement.open().unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    renameat_with(CWD, &group, CWD, &other, RenameFlags::EXCHANGE).unwrap();
    members.write_all(b"0\n").unwrap();
    assert!(action.finish().is_err());
    drop((members, action, placement));
    assert!(groups.action_uses_copy("book", "draft"));
    assert!(!groups.action_ended("book", "a-test"));
    fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
    assert!(groups.action_ended("book", "a-test"));
    assert!(!groups.action_uses_copy("book", "draft"));
}

fn check_action_exit(survives: bool) {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let placement = groups
        .action_dir("book", Some("writer"), "a-test", Some("draft"), None)
        .unwrap();
    let group = book.join("writer/project-action");
    let other = book.join("writer/other");
    for dir in [&group, &other] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
        fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
    }
    let (mut action, mut members) = placement.open().unwrap();
    let busy = if survives { &group } else { &other };
    fs::write(busy.join("cgroup.events"), "populated 1\n").unwrap();
    renameat_with(CWD, &group, CWD, &other, RenameFlags::EXCHANGE).unwrap();
    members.write_all(b"0\n").unwrap();
    let result = action.finish();
    for file in ["cgroup.procs", "cgroup.kill"] {
        assert!(fs::read(group.join(file)).unwrap().is_empty());
    }
    assert_eq!(fs::read_to_string(other.join("cgroup.procs")).unwrap(), "0\n");
    assert_eq!(fs::read_to_string(other.join("cgroup.kill")).unwrap(), "1\n");
    drop((members, action, placement));
    if survives {
        assert!(result.is_err());
        assert!(
            !groups.release_action_copy("writer"),
            "an empty replacement released a surviving worker’s copy"
        );
        assert!(groups.action_uses_copy("book", "draft"));
        assert!(
            groups
                .action_dir("book", Some("writer"), "a-next", Some("notes"), None)
                .is_none()
        );
        fs::write(other.join("cgroup.events"), "populated 0\n").unwrap();
    } else {
        result.unwrap();
    }
    assert!(groups.release_action_copy("writer"));
    assert!(!groups.action_uses_copy("book", "draft"));
}

#[test]
fn project_budgets_action_reserves_only_its_destination_until_the_nested_group_drains() {
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let book = fixture(root.path(), "book");
    let launch =
        |groups: &mut CgroupManager, copy| groups.action_dir("book", Some("writer"), "a-launch", Some(copy), None);
    let first = launch(&mut groups, "draft").unwrap();
    let action = book.join("writer/project-action");
    fs::create_dir_all(&action).unwrap();
    fs::write(action.join("cgroup.events"), "populated 0\n").unwrap();
    assert!(!groups.release_action_copy("writer"));
    assert!(launch(&mut groups, "notes").is_none());
    assert!(groups.action_uses_copy("book", "draft"));
    assert!(!groups.action_uses_copy("book", "notes"));
    fs::write(action.join("cgroup.events"), "populated 1\n").unwrap();
    drop(first);
    assert!(!groups.release_action_copy("writer"));
    assert!(launch(&mut groups, "notes").is_none());
    assert!(groups.action_uses_copy("book", "draft"));
    assert!(!groups.action_uses_copy("book", "notes"));
    assert!(!groups.action_uses_copy("other", "draft"));
    fs::write(action.join("cgroup.events"), "populated 0\n").unwrap();
    assert!(!groups.action_uses_copy("book", "draft"));
    assert!(groups.release_action_copy("writer"));
    assert!(!groups.release_action_copy("writer"));
    let _next = launch(&mut groups, "notes").unwrap();
    assert!(groups.action_uses_copy("book", "notes"));
    assert!(!groups.action_uses_copy("book", "draft"));
}

#[test]
fn machine_activity_a_foreign_group_cannot_claim_an_adopted_worker_after_its_session_leader_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    for reaped in [false, true] {
        departed_session(reaped);
    }
}

fn departed_session(reaped: bool) {
    use std::io::{BufRead, BufReader};

    let program = r#"import os, subprocess, sys
launcher = os.fork()
if launcher == 0:
    os.setpgid(0, 0)
    worker = subprocess.Popen(["sleep", "30"])
    print(worker.pid, flush=True)
    os._exit(0)
os.waitpid(launcher, 0)
print(launcher, flush=True)
sys.stdin.read()
"#;
    let mut harness = sys::spawn_harness("python3", &["-I".into(), "-c".into(), program.into()], &[], &[]).unwrap();
    let mut lines = BufReader::new(harness.stdout.take().unwrap()).lines();
    let [worker, launcher] = std::array::from_fn(|_| lines.next().unwrap().unwrap().parse::<u32>().unwrap());
    let fd = sys::PidFd::open(worker).unwrap();
    let stale = sys::start_time(worker).unwrap() - 1;
    let mut groups = CgroupManager::disabled();
    groups.prepare_work("other", Some("book"), None).unwrap();
    groups.prepare_work("current", Some("trip"), None).unwrap();
    groups.record_fallback_process("other", launcher, stale);
    groups.record_fallback_process("current", harness.id(), sys::start_time(harness.id()).unwrap());
    drop(harness.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(5);
    while sys::live_session(harness.id()).is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(sys::live_session(harness.id()).is_none());
    if reaped {
        harness.wait().unwrap();
    }
    let owner = groups.thread_id_for_pid(worker);
    let stale_stop = groups.claim_fallback(worker, (launcher, stale));
    let stale_wait = groups.pid_belongs_to_thread("other", worker, None, &[]);
    let mut pending = {
        let _pass = sys::cleanup_pass();
        groups.kill_thread_group("other", &[])
    };
    while let Some(tree) = pending.pop() {
        std::thread::sleep(tree.next.saturating_duration_since(Instant::now()));
        let _pass = sys::cleanup_pass();
        pending.extend(groups.kill_fallback_tree(tree, &[]));
    }

    let killed = fd.has_exited();
    if !killed {
        let _ = fd.terminate(true);
    }
    let _ = harness.wait();
    reap_workers(&[worker], &[]);
    assert!(!killed && !stale_stop && !stale_wait);
    assert_ne!(owner.as_deref(), Some("other"));
}

#[test]
fn machine_activity_follows_an_adopted_group_leader_and_its_child_to_the_same_session() {
    use std::io::{BufRead, BufReader};
    if !sys::in_reaper_test() {
        return;
    }
    let program = r#"import os, sys
middle = os.fork()
if middle == 0:
    leader = os.fork()
    if leader == 0:
        os.setpgid(0, 0)
        child = os.fork()
        if child == 0:
            os.execvp("sleep", ["sleep", "30"])
        print(os.getpid(), child, flush=True)
        os.execvp("sleep", ["sleep", "30"])
    os._exit(0)
os.waitpid(middle, 0)
sys.stdin.read()
"#;
    let mut harness = sys::spawn_harness("python3", &["-I".into(), "-c".into(), program.into()], &[], &[]).unwrap();
    let line = BufReader::new(harness.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    let pids: Vec<u32> = line.split(' ').map(|p| p.parse().unwrap()).collect();
    let deadline = Instant::now() + Duration::from_secs(3);
    while sys::parent_group_session(pids[0]).unwrap().0 != std::process::id() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(sys::parent_group_session(pids[0]).unwrap().0, std::process::id());
    let mut groups = CgroupManager::disabled();
    groups.prepare_work("current", Some("trip"), None).unwrap();
    groups.record_fallback_process("current", harness.id(), sys::start_time(harness.id()).unwrap());
    let owners: Vec<_> = pids.iter().map(|&p| groups.thread_id_for_pid(p)).collect();
    let listed = groups.thread_child_pids("current", Some(harness.id()), &[]);
    let seen: Vec<_> = pids.iter().map(|p| listed.contains(p)).collect();
    for &pid in &pids {
        let _ = sys::PidFd::open(pid).unwrap().terminate(true);
    }
    drop(harness.stdin.take());
    let _ = harness.wait();
    reap_workers(&pids, &[]);
    assert_eq!(owners, [Some("current".to_owned()), Some("current".to_owned())]);
    assert_eq!(seen, [true, true]);
}

#[test]
fn machine_activity_keeps_adopted_session_children_after_the_harness_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let mut other = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    let (mut groups, mut harness, mut read_pid) = moved_worker(
        r#"import os
middle = os.fork()
if middle == 0:
    print(os.getpid(), flush=True)
    input()
    if os.fork():
        os._exit(0)
    os.setsid()
    child = os.fork()
    if child == 0:
        os.execvp("sleep", ["sleep", "30"])
    print(os.getpid(), flush=True)
    print(child, flush=True)
    os.execvp("sleep", ["sleep", "30"])
os.waitpid(middle, 0)
"#,
    );
    let command = read_pid();
    groups.prepare_work("other", Some("notes"), None).unwrap();
    groups.record_fallback_process("other", other.id(), sys::start_time(other.id()).unwrap());
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(command)));
    groups.retire("review", Some(harness.id()));
    writeln!(harness.stdin.as_mut().unwrap()).unwrap();
    let pids = [read_pid(), read_pid()];
    assert!(harness.wait().unwrap().success());
    assert_eq!(sys::parent_group_session(pids[0]).unwrap().0, std::process::id());
    let claims = ["other", "review"].map(|thread| pids.map(|pid| groups.pid_belongs_to_thread(thread, pid, None, &[])));
    groups.prune_fallback_groups("review", &[]);
    groups.prepare_work("review", Some("trip"), None).unwrap();
    groups.check_reaped_commands(&[other.id()], std::iter::empty());
    let mut rows = [row("other", "notes"), row("review", "trip")];
    rows[1].working = false;
    Inspection {
        groups: groups.clone(),
        owners: HashMap::new(),
    }
    .measure(&mut rows);
    let reserved = groups.copy_in_use("review", None, &[]);
    let unverified = matches!(groups.retirement("review", None, &[]), EarlierWork::Unverified);
    groups.kill_thread_group("review", &[]);
    let alive = pids.map(|pid| {
        let fd = sys::PidFd::open(pid).unwrap();
        let live = !fd.has_exited();
        let _ = fd.terminate(true);
        live
    });
    reap_workers(&pids, &[other.id()]);
    assert!(other.wait().unwrap().success());
    groups.forget_reaped_groups();
    assert_eq!(claims, [[false; 2]; 2]);
    assert!(
        rows.iter()
            .all(|row| row.processes.iter().all(|p| !pids.contains(&p.pid)))
    );
    assert!(reserved && unverified && rows[1].retired && rows[1].working);
    assert_eq!(alive, [true; 2]);
    assert!(!groups.copy_in_use("review", None, &[]));
}

#[test]
fn machine_activity_a_reused_leaderless_group_releases_the_earlier_copy() {
    use crate::cgroup::tests::group_child;
    let mut leader = group_child(0);
    let mut worker = group_child(i32::try_from(leader.id()).unwrap());
    assert!(leader.wait().unwrap().success());
    let observed = sys::LiveProcess::read(worker.id()).unwrap().member();
    let mut group = UnresolvedGroup {
        observed,
        members: HashSet::from([(observed.pid, observed.started)]),
        sources: HashSet::new(),
        handle: None,
    };
    assert!(group.remains((observed.group, 0)));
    assert!(worker.wait().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(2);
    while sys::boot_ticks() <= observed.started {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut replacement = group_child(0);
    assert!(sys::start_time(replacement.id()).unwrap() > observed.started);
    group.observed.group = replacement.id();
    let retained = group.remains((replacement.id(), 0));
    assert!(replacement.wait().unwrap().success());
    assert!(!retained);
}

#[test]
fn machine_activity_an_unverified_fallback_does_not_prevent_verified_control_group_cleanup() {
    use crate::cgroup::tests::group_child;
    if !sys::in_reaper_test() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let mut groups = manager(root.path());
    let leaf = groups.prepare_work("review", None, None).unwrap().unwrap();
    groups.placement_disabled = true;
    let mut placed = group_child(0);
    fs::write(leaf.join("cgroup.procs"), format!("{}\n", placed.id())).unwrap();
    fs::write(leaf.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(leaf.join("cgroup.kill"), "").unwrap();
    let mut leader = group_child(0);
    let group = (leader.id(), sys::start_time(leader.id()).unwrap());
    let mut worker = group_child(i32::try_from(group.0).unwrap());
    assert!(leader.wait().unwrap().success());
    groups.record_fallback_process("review", group.0, group.1);
    groups.retire("review", Some(placed.id()));
    assert!(groups.group_current(group).is_err());
    assert!(matches!(
        groups.retirement("review", None, &[]),
        EarlierWork::Unverified
    ));
    groups.kill_thread_group("review", &[]);
    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
    let reserved = groups.copy_in_use("review", None, &[]);
    assert!(worker.wait().unwrap().success());
    assert!(placed.wait().unwrap().success());
    assert!(reserved);
    assert_eq!(fs::read(leaf.join("cgroup.kill")).unwrap(), b"1\n");
}

#[test]
fn machine_activity_only_a_foreign_unverified_group_blocks_a_moved_command() {
    use crate::cgroup::tests::{finish_pending, group_child};
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    if !sys::in_reaper_test() {
        return;
    }
    for conflict in [true, false] {
        let mut groups = CgroupManager::disabled();
        groups.prepare_work("review", Some("book"), None).unwrap();
        let mut leader = group_child(0);
        let group = (leader.id(), sys::start_time(leader.id()).unwrap());
        let pgid = i32::try_from(group.0).unwrap();
        let mut worker = Command::new("sh")
            .args(["-c", "read line; setsid sh -c 'echo $$; exec cat'; :"])
            .process_group(pgid)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut peer = group_child(pgid);
        let pid = worker.id();
        groups.record_fallback_process("review", group.0, group.1);
        groups.group_handles.remove(&group);
        assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(pid)));
        groups.retire("review", Some(group.0));
        assert!(leader.wait().unwrap().success());
        groups.prune_fallback_groups("review", &[]);
        if conflict {
            groups.record_fallback_process("other", group.0, group.1);
        }
        assert!(groups.group_current(group).is_err());
        writeln!(worker.stdin.as_mut().unwrap()).unwrap();
        let mut output = BufReader::new(worker.stdout.take().unwrap()).lines();
        let child = output.next().unwrap().unwrap().parse::<u32>().unwrap();
        let owner = groups.identified_thread(pid);
        let child_owner = groups.identified_thread(child);
        let visible = inspect_workers(&groups, "trip");
        let belongs = groups.pid_belongs_to_thread("review", pid, None, &[]);
        let member = sys::LiveProcess::read(pid).unwrap().member();
        if conflict {
            worker.kill().unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !sys::parent_group_session(child).is_some_and(|(parent, _, _)| parent == std::process::id()) {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let exit = groups.owner_at_exit(pid, Some(member), None, &[]);
            assert!(exit.is_none());
            assert!(groups.unresolved_commands("review"));
            assert!(worker.wait().unwrap().signal().is_some());
            let _ = sys::PidFd::open(child).unwrap().terminate(true);
            let _ = sys::PidFd::open(peer.id()).unwrap().terminate(true);
            reap_workers(&[child], &[peer.id()]);
            let _ = peer.wait();
            continue;
        }
        let exit = groups.owner_at_exit(pid, Some(member), None, &[]);
        let pending = {
            let _pass = sys::cleanup_pass();
            groups.kill_thread_group("review", &[])
        };
        finish_pending(&mut groups, pending);
        let status = worker.wait().unwrap();
        reap_workers(&[child], &[peer.id()]);
        assert!(peer.wait().unwrap().success());
        let expected = (!conflict).then_some("review");
        assert_eq!(owner.is_err(), conflict);
        assert_eq!(child_owner.is_err(), conflict);
        assert_eq!(owner.ok().flatten().as_deref(), expected);
        assert_eq!(child_owner.ok().flatten().as_deref(), expected);
        assert_eq!(exit.as_ref().map(|(owner, _)| owner.as_str()), expected);
        assert_eq!(belongs, !conflict);
        assert_eq!(visible.len(), if conflict { 0 } else { 2 });
        for process in visible {
            assert!([pid, child].contains(&process.pid));
            assert_eq!(process.project.as_deref(), Some("book"));
        }
        assert_eq!(status.signal(), (!conflict).then_some(libc::SIGKILL));
    }
}

#[test]
fn project_budgets_keep_a_moved_workers_group_after_the_private_harness_exits() {
    use std::io::{BufRead, BufReader};

    if !sys::in_reaper_test() {
        return;
    }
    for split in ["same", "before", "after"] {
        let root = tempfile::tempdir().unwrap();
        let mut groups = manager(root.path());
        for (thread, project) in [("editor", "book"), ("planner", "trip")] {
            fixture(root.path(), project);
            groups.prepare_work(thread, Some(project), Some(budget())).unwrap();
        }
        groups.placement_disabled = true;
        groups.prepare_work("review", Some("book"), Some(budget())).unwrap();
        let program = r#"import os, signal, subprocess, sys
read, write = os.pipe()
if os.fork() == 0:
    os.close(read)
    signal.alarm(30)
    if sys.argv[1] == "before":
        os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    input()
    if sys.argv[1] == "after":
        os.setpgid(0, 0)
    child = subprocess.Popen(["cat"], stdin=subprocess.PIPE)
    print(child.pid, flush=True)
    input()
    os.close(write)
    sys.stdin.read()
    child.communicate()
    os._exit(0)
os.close(write)
os.read(read, 1)
"#;
        let mut harness = sys::spawn_harness(
            "python3",
            &["-I".into(), "-c".into(), program.into(), split.into()],
            &[],
            &[],
        )
        .unwrap();
        let leader = harness.id();
        let birth = sys::start_time(leader).unwrap();
        groups.record_fallback_process("review", leader, birth);
        let mut lines = BufReader::new(harness.stdout.take().unwrap()).lines();
        let mut read_pid = || lines.next().unwrap().unwrap().parse::<u32>().unwrap();
        let mut input = harness.stdin.take().unwrap();
        let worker = read_pid();
        let worker_id = (worker, sys::start_time(worker).unwrap());
        assert_eq!(sys::live_session(worker), Some((leader, worker_id.1)));
        assert_eq!(groups.thread_id_for_pid(worker).as_deref(), Some("review"));
        assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(worker)));
        writeln!(input).unwrap();
        let child = read_pid();
        let child_id = (child, sys::start_time(child).unwrap());
        let group = if split == "same" { leader } else { worker };
        for (pid, started) in [worker_id, child_id] {
            assert_eq!(sys::process_group(pid), Some(group));
            assert_eq!(sys::live_session(pid), Some((leader, started)));
        }
        let observe = |groups: &CgroupManager, tracked: bool| {
            let scan = Inspection {
                groups: groups.clone(),
                owners: if tracked {
                    HashMap::from([("review".into(), worker_owner(worker))])
                } else {
                    HashMap::new()
                },
            };
            let mut rows = [row("review", "trip")];
            scan.measure(&mut rows);
            let count = [worker, child].map(|pid| {
                rows[0]
                    .processes
                    .iter()
                    .filter(|p| p.pid == pid && p.project.as_deref() == Some("book"))
                    .count()
            });
            let command = rows[0]
                .processes
                .iter()
                .any(|p| p.pid == worker && p.role == ProcessRole::Command && p.turn == Some(1));
            let listed = scan
                .projects(&rows, None, Vec::new())
                .iter()
                .any(|p| p.project == "book");
            let bytes = groups.resources("book", Some(budget())).memory_bytes;
            (count, command, listed, bytes)
        };
        let before = observe(&groups, true);
        groups.retire("review", Some(leader));
        writeln!(input).unwrap();
        assert!(harness.wait().unwrap().success());
        let departed = observe(&groups, true);
        groups.prune_fallback_groups("review", &[]);
        groups.forget_reaped_groups();
        let tracked = observe(&groups, true);
        let retired = observe(&groups, false);
        for (pid, started) in [worker_id, child_id] {
            assert_eq!(sys::live_session(pid), Some((leader, started)));
            assert_eq!(sys::process_group(pid), Some(group));
        }
        let original =
            [worker_id, child_id].map(|id| groups.process_project("review", id, None).project() == Some("book"));
        let members = [worker, child].map(|pid| groups.thread_id_for_pid(pid));
        let copy = groups.copy_in_use("review", None, &[]);
        assert_eq!(before, ([1, 1], true, true, None), "{split}");
        assert_eq!(original, [true, true], "{split}");
        assert_eq!(departed, before, "{split}");
        assert_eq!(tracked, before, "{split}");
        assert_eq!(retired, ([1, 1], false, true, None), "{split}");
        assert_eq!(members, [Some("review".into()), Some("review".into())]);
        assert!(copy);
        assert!(groups.retired("review"));
        let work = groups.background("review", None, &[]);
        assert!(work.present());
        assert_eq!(work.count(), Some(2));
        if split == "after" {
            fs::rename(root.path().join("threads"), root.path().join("unreadable")).unwrap();
            assert!(groups.copy_in_use("review", None, &[]));
            assert!(groups.retired("review"));
            let work = groups.background("review", None, &[]);
            assert!(!work.present());
            assert_eq!(work.count(), None);
            assert!(groups.thread_child_pids("review", None, &[]).is_empty());
            assert!(groups.needs_new_group("review", Some("notes"), ProcessOwners::default));
            assert!(groups.kill_thread_group("review", &[]).is_empty());
            fs::rename(root.path().join("unreadable"), root.path().join("threads")).unwrap();
            assert_eq!(observe(&groups, true), before);
            assert!(!groups.needs_new_group("review", Some("notes"), ProcessOwners::default));
            assert_eq!(groups.placed_project("review"), Some("notes"));
            assert_eq!(observe(&groups, true), before);
            let leaf = groups.leaf_dir("planner").unwrap();
            fs::write(leaf.join("cgroup.procs"), format!("{worker}\n{child}\n")).unwrap();
            assert!(groups.thread_child_pids("review", None, &[]).is_empty());
            assert_eq!(groups.thread_id_for_pid(worker).as_deref(), Some("planner"));
            assert!(!groups.copy_in_use("review", None, &[]));
            assert!(groups.kill_thread_group("review", &[]).is_empty());
            for (pid, started) in [worker_id, child_id] {
                assert_eq!(sys::live_session(pid), Some((leader, started)));
            }
        }
        drop(input);
        reap_workers(&[worker, child], &[]);
        groups.prune_fallback_groups("review", &[]);
        assert_eq!(groups.resources("book", Some(budget())).memory_bytes, Some(1048576));
        assert!(!groups.retired("review"));
    }
}

#[test]
fn one_cleanup_pass_stops_only_the_verified_family_after_its_project_move() {
    use crate::cgroup::tests::finish_pending;
    use std::io::{BufRead, BufReader};

    if !sys::in_reaper_test() {
        return;
    }
    let program = r#"import os, signal, subprocess, sys
split = sys.argv[1] == "split"
read, write = os.pipe()
worker = os.fork()
if worker == 0:
    signal.alarm(30)
    if split:
        os.setpgid(0, 0)
    os.write(write, b"1")
    input()
    os.write(write, b"2")
    input()
    child = subprocess.Popen(["sleep", "30"])
    print(child.pid, flush=True)
    if input() == "fork":
        late = subprocess.Popen(["sleep", "30"], start_new_session=True)
        print(late.pid, flush=True)
        input()
    os._exit(0)
os.read(read, 1)
peer = os.fork()
if peer == 0:
    os.setpgid(0, worker if split else 0)
    os.write(write, b"3")
    os.execlp("sleep", "sleep", "30")
os.read(read, 1)
print(worker, peer, flush=True)
os.read(read, 1)
"#;
    for (split, adopted) in [(false, false), (true, false), (true, true)] {
        let mode = if split { "split" } else { "original" };
        let mut groups = CgroupManager::disabled();
        groups.prepare_work("review", Some("book"), None).unwrap();
        let mut harness = sys::spawn_harness(
            "python3",
            &["-I".into(), "-c".into(), program.into(), mode.into()],
            &[],
            &[],
        )
        .unwrap();
        let mut output = BufReader::new(harness.stdout.take().unwrap()).lines();
        let mut input = harness.stdin.take().unwrap();
        let line = output.next().unwrap().unwrap();
        let (worker, peer) = line.split_once(' ').unwrap();
        let worker = worker.parse::<u32>().unwrap();
        let peer = peer.parse::<u32>().unwrap();
        let peer_fd = sys::PidFd::open(peer).unwrap();
        let leader = harness.id();
        groups.record_fallback_process("review", leader, sys::start_time(leader).unwrap());
        assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(worker)));
        let worker_id = (worker, sys::start_time(worker).unwrap());
        groups.retire("review", Some(leader));
        writeln!(input).unwrap();
        assert!(harness.wait().unwrap().success());
        groups.prune_fallback_groups("review", &[]);
        writeln!(input).unwrap();
        let child = output.next().unwrap().unwrap().parse::<u32>().unwrap();
        let child_fd = sys::PidFd::open(child).unwrap();
        let worker_fd = sys::PidFd::open(worker).unwrap();
        let group = if split { worker } else { leader };
        assert_eq!(sys::process_group(peer), Some(if split { worker } else { peer }));
        assert_eq!(sys::process_group(child), Some(group));
        assert_eq!(groups.thread_id_for_pid(child).as_deref(), Some("review"));
        let snapshot = inspect_workers(&groups, "trip");
        if adopted {
            writeln!(input).unwrap();
            reap_workers(&[worker], &[]);
        }
        let stale = (peer, sys::start_time(peer).unwrap() - 1);
        groups
            .command_history("review")
            .unwrap()
            .commands()
            .insert(stale, worker_id);
        assert_eq!(groups.thread_id_for_pid(peer), None);
        let foreign = groups.pid_belongs_to_thread("review", peer, None, &[]);
        let visible = inspect_workers(&groups, "trip");
        let owner = groups.thread_id_for_pid(child);
        if adopted {
            sys::disable_child_lists_for_test();
        } else {
            sys::REFUSE_SIGNALS_TO.set(Some(worker));
        }
        let pending = {
            let _pass = sys::cleanup_pass();
            groups.kill_thread_group("review", &[])
        };
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].root, if adopted { child } else { group });
        finish_pending(&mut groups, pending);
        if !adopted {
            assert!(!worker_fd.has_exited());
            writeln!(input, "fork").unwrap();
            let late = output.next().unwrap().unwrap().parse::<u32>().unwrap();
            let late_fd = sys::PidFd::open(late).unwrap();
            sys::REFUSE_SIGNALS_TO.set(Some(late));
            groups.forget_reaped_groups();
            let next = groups.next_fallback_check().unwrap();
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            let pending = {
                let _pass = sys::cleanup_pass();
                groups.retry_fallback_kills(|_| Vec::new())
            };
            assert_eq!(pending.len(), 1);
            finish_pending(&mut groups, pending);
            sys::REFUSE_SIGNALS_TO.set(None);
            reap_workers(&[worker, child], &[late, peer]);
            groups.forget_reaped_groups();
            let owner = groups.thread_id_for_pid(late);
            let reserved = groups.copy_in_use("review", None, &[]);
            let survivor = inspect_workers(&groups, "trip");
            if let Some(next) = groups.next_fallback_check() {
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
                assert!(groups.retry_fallback_kills(|_| Vec::new()).is_empty());
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while !late_fd.has_exited() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            let stopped = late_fd.has_exited();
            let _ = late_fd.terminate(true);
            reap_workers(&[late], &[peer]);
            assert_eq!(owner.as_deref(), Some("review"));
            assert!(reserved && stopped);
            assert_eq!(survivor.len(), 1, "{survivor:?}");
            assert_eq!(survivor[0].pid, late);
            assert_eq!(survivor[0].project.as_deref(), Some("book"));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while (!child_fd.has_exited() || !worker_fd.has_exited()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let stopped = [worker_fd.has_exited(), child_fd.has_exited(), peer_fd.has_exited()];
        drop(input);
        for fd in [worker_fd, child_fd] {
            let _ = fd.terminate(true);
        }
        reap_workers(&[worker, child], &[peer]);
        groups.forget_reaped_groups();
        let released = !groups.copy_in_use("review", None, &[]) && !groups.retired("review");
        let _ = peer_fd.terminate(true);
        reap_workers(&[peer], &[]);
        assert_eq!(stopped, [true, true, false], "adopted={adopted}");
        assert!(released);
        assert!(groups.next_fallback_check().is_none());
        assert_eq!(owner.as_deref(), Some("review"));
        assert!(!foreign);
        assert_eq!(snapshot.len(), 2, "{snapshot:?}");
        assert_eq!(visible.len(), if adopted { 1 } else { 2 }, "{visible:?}");
        for process in snapshot.iter().chain(&visible) {
            assert!([worker, child].contains(&process.pid));
            assert_eq!(process.project.as_deref(), Some("book"));
        }
    }
}

#[test]
fn project_budgets_keep_a_workers_existing_child_when_both_parents_exit_at_the_move() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut groups, mut harness, mut read_pid) = moved_worker(
        r#"import os, subprocess
worker = os.fork()
if worker == 0:
    os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    child = subprocess.Popen(["sleep", "30"])
    print(child.pid, flush=True)
    input()
    os._exit(0)
os.waitpid(worker, 0)
"#,
    );
    let worker = read_pid();
    let child = read_pid();
    let fd = sys::PidFd::open(child).unwrap();
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(worker)));
    groups.retire("review", Some(harness.id()));
    writeln!(harness.stdin.as_mut().unwrap()).unwrap();
    assert!(harness.wait().unwrap().success());
    groups.prune_fallback_groups("review", &[]);
    let owner = groups.thread_id_for_pid(child);
    let reserved = groups.copy_in_use("review", None, &[]);
    let visible = inspect_workers(&groups, "trip");
    let _ = fd.terminate(true);
    reap_workers(&[child], &[]);
    groups.forget_reaped_groups();
    assert_eq!(owner.as_deref(), Some("review"));
    assert!(reserved);
    assert_eq!(visible.len(), 1, "{visible:?}");
    assert_eq!(visible[0].pid, child);
    assert_eq!(visible[0].project.as_deref(), Some("book"));
    assert!(!groups.copy_in_use("review", None, &[]));
}

#[test]
fn one_cleanup_pass_direct_stop_keeps_a_moved_commands_exits_and_rechecks_its_forks() {
    if !sys::in_reaper_test() {
        return;
    }
    for expired in [false, true] {
        direct_stop_rechecks_a_late_fork(expired);
    }
}

fn direct_stop_rechecks_a_late_fork(expired: bool) {
    let (mut groups, mut harness, mut read_pid) = moved_worker(
        r#"import os, signal, subprocess
r, w = os.pipe()
if os.fork() == 0:
    signal.alarm(30)
    os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    input()
    os.close(w)
    input()
    short = os.fork()
    if short == 0:
        os._exit(17)
    print(short, flush=True)
    input()
    late = subprocess.Popen(["sleep", "30"], start_new_session=True)
    print(late.pid, flush=True)
    input()
    os._exit(0)
os.close(w)
os.read(r, 1)
"#,
    );
    let worker = read_pid();
    let member = sys::LiveProcess::read(worker).unwrap().member();
    let mut input = harness.stdin.take().unwrap();
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(worker)));
    groups.retire("review", Some(harness.id()));
    writeln!(input).unwrap();
    assert!(harness.wait().unwrap().success());
    groups.prune_fallback_groups("review", &[]);
    writeln!(input).unwrap();
    let short = read_pid();
    let deadline = Instant::now() + Duration::from_secs(2);
    while sys::process_state(short) != Some('Z') && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(sys::process_state(short), Some('Z'));
    assert!(!groups.pid_belongs_to_thread("other", short, None, &[]));
    let belongs = groups.pid_belongs_to_thread("review", short, None, &[]);
    assert!(!groups.thread_child_pids("review", None, &[]).contains(&short));
    sys::REFUSE_SIGNALS_TO.set(Some(worker));
    assert!(groups.kill_thread_group("review", &[]).is_empty());
    let marked = groups.ending_member("review", member);
    let scheduled = groups.next_fallback_check().is_some();
    if expired {
        expire_stop_retries(&mut groups);
    }
    writeln!(input, "fork").unwrap();
    let late = read_pid();
    let late_fd = sys::PidFd::open(late).unwrap();
    let fork = sys::LiveProcess::read(late).unwrap().member();
    sys::REFUSE_SIGNALS_TO.set(Some(late));
    assert!(groups.kill_thread_group("review", &[]).is_empty());
    sys::REFUSE_SIGNALS_TO.set(None);
    reap_workers(&[worker, short], &[late]);
    groups.forget_reaped_groups();
    let retried = groups.ending_member("review", fork);
    if let Some(next) = groups.next_fallback_check() {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        assert!(groups.retry_fallback_kills(|_| Vec::new()).is_empty());
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while !late_fd.has_exited() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped = late_fd.has_exited();
    let _ = late_fd.terminate(true);
    reap_workers(&[late], &[]);
    groups.forget_reaped_groups();
    assert!(belongs);
    assert!(marked && scheduled);
    assert!(
        retried && stopped,
        "expired={expired} retried={retried} stopped={stopped}"
    );
    assert!(groups.next_fallback_check().is_none());
}

fn expire_stop_retries(groups: &mut CgroupManager) {
    for _ in 0..8 {
        let Some(next) = groups.next_fallback_check() else {
            break;
        };
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        assert!(groups.retry_fallback_kills(|_| Vec::new()).is_empty());
    }
    assert!(groups.next_fallback_check().is_none());
}

#[test]
fn one_cleanup_pass_direct_stop_rechecks_the_original_group_after_a_moved_worker_forks_and_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut groups, mut harness, mut read_pid) = moved_worker(
        r#"import os, signal, subprocess
r, w = os.pipe()
if os.fork() == 0:
    signal.alarm(30)
    print(os.getpid(), flush=True)
    input()
    os.close(w)
    input()
    late = subprocess.Popen(["sleep", "30"])
    print(late.pid, flush=True)
    os._exit(0)
os.close(w)
os.read(r, 1)
"#,
    );
    let worker = read_pid();
    let group = (harness.id(), sys::start_time(harness.id()).unwrap());
    assert_eq!(sys::process_group(worker), Some(group.0));
    let mut input = harness.stdin.take().unwrap();
    assert!(!groups.needs_new_group("review", Some("trip"), || worker_owner(worker)));
    groups.retire("review", Some(group.0));
    writeln!(input).unwrap();
    assert!(harness.wait().unwrap().success());
    groups.prune_fallback_groups("review", &[]);
    assert!(groups.group_current(group).unwrap());
    sys::REFUSE_SIGNALS_TO.set(Some(worker));
    assert!(groups.kill_thread_group("review", &[]).is_empty());
    assert!(groups.next_fallback_check().is_some());
    expire_stop_retries(&mut groups);
    assert!(groups.tracks_fallback("review", group));
    assert!(groups.kill_thread_group("review", &[]).is_empty());
    sys::REFUSE_SIGNALS_TO.set(None);
    writeln!(input, "fork").unwrap();
    let late = read_pid();
    let fd = sys::PidFd::open(late).unwrap();
    reap_workers(&[worker], &[late]);
    groups.forget_reaped_groups();
    let owner = groups.thread_id_for_pid(late);
    let next = groups.next_fallback_check();
    if let Some(next) = next {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        assert!(groups.retry_fallback_kills(|_| Vec::new()).is_empty());
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while !fd.has_exited() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped = fd.has_exited();
    let _ = fd.terminate(true);
    reap_workers(&[late], &[]);
    groups.forget_reaped_groups();
    assert_eq!(owner.as_deref(), Some("review"));
    assert!(next.is_some() && stopped, "retry={next:?} stopped={stopped}");
    assert!(groups.next_fallback_check().is_none());
}

#[test]
fn a_detached_earlier_peer_is_preserved_as_unresolved_work() {
    use std::io::{BufRead, BufReader};

    let mut child = Command::new("python3")
        .args([
            "-I",
            "-c",
            "import os; input(); os.setsid(); print(os.getpid(), flush=True); input()",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let process = sys::LiveProcess::read(child.id()).unwrap();
    let identity = (process.pid, process.started);
    let history = History {
        earlier: HashMap::from([(
            identity,
            EarlierProcess {
                group: process.group,
                session: process.session,
                origin: Origin::Known(Some("trip".into())),
                role: EarlierRole::Unverified,
            },
        )]),
        ..Default::default()
    };
    let mut groups = CgroupManager::disabled();
    groups.groups.assign(
        "thread",
        Placement {
            project: Some("book".into()),
            history: Some(Arc::new(history)),
        },
    );
    let history = groups.command_history("thread").unwrap();
    groups.keep_survivors("thread", history, identity, &[], None, ([process], None));
    assert!(history.unresolved().is_empty());
    writeln!(child.stdin.as_mut().unwrap()).unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(output.next().unwrap().unwrap(), child.id().to_string());
    let detached = sys::LiveProcess::read(child.id()).unwrap();
    assert_ne!(detached.session, process.session);
    groups.keep_survivors("thread", history, identity, &[], None, ([detached], None));
    let reserved = groups.copy_in_use("thread", None, &[]);
    let projects: Vec<_> = groups.fallback_projects().map(|(_, id)| id.to_string()).collect();
    writeln!(child.stdin.as_mut().unwrap()).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(reserved);
    assert_eq!(projects, ["trip"]);
    assert!(!groups.copy_in_use("thread", None, &[]));
}
