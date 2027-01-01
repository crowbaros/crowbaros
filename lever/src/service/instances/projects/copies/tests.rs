use super::super::{
    AssignmentCheck, FolderRules, PendingProject, Preparing, ProjectCheck, ProjectResult, Slot, StartCheck, StartCopy,
};
use super::*;
use crate::factory::ProductionHarnessFactory;
use crate::harness::HarnessConfig;
use crate::project::copies::{CopyPlan, CopyTask, PersonSettings, SettingsFiles};
use crate::service::decode::{MainCaller, MainProof};
use crate::service::ops::{AutomaticWork, CheckedStart, StartFolder};
use crate::service::wire;
use crate::settings::{LeverSettings, SettingsManager};
use crate::store::{CheckedFolder, DelegateGroup, Store};
use crowbar_protocol::lever::{CopyStart, HarnessKind};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

const LIMIT: Duration = Duration::from_secs(120);
const PARENT: &str = "t-parent";

struct Desk {
    dir: PathBuf,
    source: PathBuf,
    service: Service,
    log: Log,
    person: crate::channel::PeerProcess,
    project: String,
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .envs([("GIT_AUTHOR_NAME", "Test"), ("GIT_AUTHOR_EMAIL", "test@example.org")])
        .envs([
            ("GIT_COMMITTER_NAME", "Test"),
            ("GIT_COMMITTER_EMAIL", "test@example.org"),
        ])
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn files(root: &Path, git: bool) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(at) = folders.pop() {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_owned();
            let kind = path.symlink_metadata().unwrap();
            if kind.is_dir() {
                if git || name != Path::new(".git") {
                    folders.push(path);
                }
            } else if kind.is_symlink() {
                found.insert(name, fs::read_link(path).unwrap().into_os_string().into_encoded_bytes());
            } else {
                found.insert(name, fs::read(path).unwrap());
            }
        }
    }
    found
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + LIMIT;
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Desk {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-copies-{}", crate::sys::random_hex(12)));
        let source = dir.join("Book");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("text"), "original").unwrap();
        fs::create_dir(dir.join("state")).unwrap();
        let pid = std::process::id();
        let mut desk = Self {
            log: Log::open(dir.join("lever.log")).unwrap(),
            person: crate::channel::PeerProcess {
                pid,
                start_time: crate::sys::start_time(pid),
            },
            project: String::new(),
            service: Self::service(&dir),
            dir,
            source,
        };
        let opened = desk.ask(&json!({"op":"open-project","path":desk.source}));
        desk.project = opened["project"].as_str().unwrap().to_owned();
        desk.sql(&format!(
            "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('{PARENT}','opencode','OpenCode','ask-first','Parent','/work/Notes',1,1)"
        ));
        desk
    }

    fn service(dir: &Path) -> Service {
        let state = dir.join("state");
        Service::new(
            Store::open(&state.join("lever.sqlite"), wire::unix_now()).unwrap(),
            Some(HarnessConfig {
                id: "fake".into(),
                name: "Fake".into(),
                program: "fake-harness".into(),
                args: Vec::new(),
                env: Vec::new(),
                watch_paths: Vec::new(),
                kind: HarnessKind::Acp,
            }),
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        )
    }

    fn restart(&mut self) {
        self.service.instances.copies.clear();
        self.service = Self::service(&self.dir);
        self.service.clear_unfinished_copies(&mut self.log);
    }

    fn for_task(source: CopyFolder) -> CopySource {
        let task = CopyTask {
            parent: PARENT.into(),
            from: source.clone(),
            harness: "Claude Code".into(),
            settings: SettingsFiles::NONE,
            person: PersonSettings {
                home: "/".into(),
                folders: Vec::new(),
                files: Vec::new(),
                variables: Vec::new(),
            },
            acts_freely: true,
            lever_settings: None,
        };
        CopySource {
            task: Some(task),
            ..source.into()
        }
    }

    fn create(&mut self, key: &str) -> Value {
        let mut request = serde_json::to_value(self.request(key)).unwrap();
        request["op"] = json!("create-project-copy");
        self.ask(&request)
    }

    fn ask(&mut self, request: &Value) -> Value {
        let first = self
            .service
            .handle_request_from(90, true, false, Some(self.person), request, &mut self.log);
        if let Some(reply) = first.reply {
            return serde_json::to_value(reply).unwrap();
        }
        self.wait_for_reply(request)
    }

    fn wait_for_reply(&mut self, request: &Value) -> Value {
        let end = Instant::now() + LIMIT;
        loop {
            let replies = self.service.on_wake(&mut self.log).replies;
            if let Some(reply) = replies.into_iter().find(|reply| reply.peer_id == 90) {
                return reply.message;
            }
            assert!(Instant::now() < end, "{request}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn sql(&self, text: &str) {
        let db = rusqlite::Connection::open(self.dir.join("state/lever.sqlite")).unwrap();
        db.execute_batch(text).unwrap();
    }

    fn rows(&self) -> BTreeMap<String, Option<String>> {
        let db = rusqlite::Connection::open(self.dir.join("state/lever.sqlite")).unwrap();
        let mut rows = db.prepare("SELECT id,setup FROM project_copies").unwrap();
        rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn copies(&self) -> PathBuf {
        self.dir.join("state/copies")
    }

    fn folders(&self) -> BTreeSet<String> {
        let Ok(found) = fs::read_dir(self.copies()) else {
            return BTreeSet::new();
        };
        found
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn holds_only(&mut self, copies: &[&ProjectCopy]) {
        let ids: BTreeSet<_> = copies.iter().map(|copy| copy.id.clone()).collect();
        until("the other copies go", || {
            self.service.advance_unused_copies(&mut self.log);
            self.folders() == ids
        });
        assert_eq!(self.rows().into_keys().collect::<BTreeSet<_>>(), ids);
    }

    fn request(&self, key: &str) -> CreateProjectCopy {
        CreateProjectCopy {
            project: self.project.clone(),
            key: key.into(),
            folder: None,
            start: CopyStart::Current,
            branch: None,
            exclude: Vec::new(),
            compare_with: None,
        }
    }

    fn copy_from(&mut self, key: &str, from: &Path, managed: Option<&ProjectCopy>) -> ProjectCopy {
        let request = self.request(key);
        let Ok(CopyPlan::New { source, state }) = self.service.recorded().copy_plan(&request) else {
            panic!("a new copy");
        };
        let mut source = Self::for_task(source);
        source.managed = managed.map(|copy| Box::new(copy.clone()));
        source.task.as_mut().unwrap().from = CopyFolder {
            path: from.to_str().unwrap().into(),
            identity: crowbar_protocol::lever::DirectoryIdentity::at(from).unwrap().0,
        };
        let order = CopyOrder {
            request,
            source,
            state,
            launch: None,
            update: None,
            until: None,
        };
        assert!(self.service.start_copy(None, order).reply.is_none());
        let mut ended = Ended::new();
        self.settle(&mut ended);
        let made = ended.remove(key).unwrap().unwrap();
        *self.service.recorded().managed_copy(&self.project, &made.id).unwrap()
    }

    fn order(&mut self, peer: u64, request: CreateProjectCopy, task: bool, until: Option<Instant>) -> Option<Value> {
        let Ok(CopyPlan::New { source, state }) = self.service.recorded().copy_plan(&request) else {
            panic!("a new copy");
        };
        if task && matches!(request.start, CopyStart::RecoveryPoint(_)) {
            self.prepares(peer, "work", 1, vec![ordered(&request.key)]);
        }
        let source = if task { Self::for_task(source) } else { source.into() };
        let order = CopyOrder {
            request,
            source,
            state,
            launch: None,
            update: None,
            until,
        };
        let reply = self.service.start_copy(Some(peer), order).reply?;
        Some(serde_json::to_value(reply).unwrap())
    }

    fn give(&mut self, peer: u64, key: &str) {
        let request = self.request(key);
        assert_eq!(self.order(peer, request, true, None), None);
    }

    fn job(&self, key: &str) -> Option<&PendingCopy> {
        self.service.instances.copies.iter().find(|job| job.request.key == key)
    }

    fn running(&self, tasks: bool) -> usize {
        let jobs = self.service.instances.copies.iter();
        jobs.filter(|job| job.worker.is_some() && (job.task.is_some() || !tasks))
            .count()
    }

    fn advance(&mut self, ended: &mut Ended) {
        for done in self.service.advance_copies(&mut self.log) {
            let (name, result) = match done {
                CopyCompletion::Task(key, result) => (
                    key,
                    result.map(|slot| match slot {
                        Slot::Made(copy, _) => copy,
                        _ => panic!("expected a new copy"),
                    }),
                ),
                CopyCompletion::Project(reply) => {
                    let message = serde_json::to_value(&reply.message).unwrap();
                    let copy = serde_json::from_value(message["copy"].clone());
                    let said = message["message"].as_str().unwrap_or_default().to_owned();
                    let result = copy.map_err(|_| ProjectError::Filesystem(said));
                    (format!("peer {}", reply.peer_id), result)
                }
                CopyCompletion::Launch(..) | CopyCompletion::RetryLaunch(_) => panic!("no launch was asked for"),
            };
            assert!(ended.insert(name.clone(), result).is_none(), "{name} ended twice");
        }
    }

    fn settle(&mut self, ended: &mut Ended) {
        until("every copy ends", || {
            self.advance(ended);
            self.service.advance_unused_copies(&mut self.log);
            self.service.instances.copies.is_empty() && self.service.instances.unused_copies.iter().next().is_none()
        });
    }

    fn made(&mut self, key: &str) -> ProjectCopy {
        self.give(1, key);
        let mut ended = Ended::new();
        self.settle(&mut ended);
        *ended.remove(key).unwrap().unwrap()
    }

    fn missing_source(&self) -> String {
        format!(
            "The folder is missing or was replaced. Check {}.",
            self.source.display()
        )
    }
}

type Ended = BTreeMap<String, Result<Box<ProjectCopy>, ProjectError>>;

impl Drop for Desk {
    fn drop(&mut self) {
        self.service.instances.copies.clear();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn said(result: &Result<Box<ProjectCopy>, ProjectError>) -> &str {
    result.as_ref().unwrap_err().message()
}

fn at(copy: &ProjectCopy) -> &Path {
    Path::new(&copy.working.path)
}

impl Desk {
    fn saved_request(&mut self) -> CreateProjectCopy {
        use crate::project::{history, recovery::Start};
        use crowbar_protocol::lever::RecoveryStart;

        self.sql(&format!(
            "UPDATE threads SET project_id='{}',project_state='chosen',cwd='{}' WHERE id='{PARENT}';
             INSERT INTO turns(thread_id,turn_number,message,state,created_at) VALUES ('{PARENT}',1,'Read','done',1)",
            self.project,
            self.source.display(),
        ));
        let keeper = self.service.recovery_keeper().unwrap();
        let target = self.service.recorded().change_target(PARENT, 1).unwrap().unwrap();
        let point = self.service.record().begin_recovery_point(&target).unwrap();
        self.sql("UPDATE threads SET title='<shared-clipboard>omit</shared-clipboard>'");
        let choices = self
            .service
            .recorded()
            .copy_choices(&self.project, std::slice::from_ref(&point))
            .unwrap();
        assert_eq!(choices[0].title, "Untitled thread");
        let mut snapshot = history::capture(&target.scope, &[], history::TimeLimits::new(LIMIT, LIMIT));
        assert!(keeper.save_start(Start {
            point,
            project: target.project,
            at: 1,
            scope: target.scope,
            large: snapshot.take_large(),
            snapshot: Arc::new(snapshot),
        }));
        fs::write(self.source.join("text"), "later").unwrap();
        let mut request = self.request("earlier");
        request.start = CopyStart::RecoveryPoint(RecoveryStart {
            thread: PARENT.into(),
            turn: 1,
        });
        request
    }
}

#[test]
fn registering_an_unrelated_folder_during_a_saved_copy_is_harmless() {
    for same_project in [false, true] {
        let mut desk = Desk::new();
        let other = desk.dir.join("Another");
        fs::create_dir(&other).unwrap();
        let request = desk.saved_request();
        desk.service.hold_pending_copies_for_test(true);
        assert_eq!(desk.order(1, request, true, None), None);
        until("a complete copy waiting for publication", || {
            desk.folders().iter().any(|name| name.starts_with(".preparing-"))
        });
        let register = if same_project {
            json!({"op":"add-project-folder","project":desk.project,"path":other})
        } else {
            json!({"op":"open-project","path":other})
        };
        let answer = desk.ask(&register);
        assert_eq!(answer["reply"], "project-saved", "{answer}");
        desk.service.hold_pending_copies_for_test(false);
        let mut ended = Ended::new();
        desk.settle(&mut ended);
        let copy = ended["earlier"].as_ref().unwrap();
        desk.holds_only(&[copy]);
        assert_eq!(fs::read(at(copy).join("text")).unwrap(), b"original");
        assert_eq!(fs::read(desk.source.join("text")).unwrap(), b"later");
    }
}

#[test]
fn a_new_project_inside_a_saved_copy_needs_a_retry_before_publication() {
    let mut desk = Desk::new();
    let nested = desk.source.join("Appendix");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("text"), "separate").unwrap();
    let request = desk.saved_request();
    desk.service.hold_pending_copies_for_test(true);
    assert_eq!(desk.order(1, request.clone(), true, None), None);
    until("a complete copy waiting for publication", || {
        desk.folders().iter().any(|name| name.starts_with(".preparing-"))
    });
    let answer = desk.ask(&json!({"op":"open-project","path":nested}));
    assert_eq!(answer["reply"], "project-saved", "{answer}");
    desk.service.hold_pending_copies_for_test(false);
    let mut ended = Ended::new();
    desk.settle(&mut ended);
    let reason = said(&ended["earlier"]);
    assert!(reason.contains("Try again"), "{reason}");
    desk.holds_only(&[]);
    assert_eq!(desk.order(1, request, true, None), None);
    let mut retried = Ended::new();
    desk.settle(&mut retried);
    let copy = retried["earlier"].as_ref().unwrap();
    assert!(!at(copy).join("Appendix").exists());
    assert_eq!(fs::read(nested.join("text")).unwrap(), b"separate");
}

#[test]
fn a_saved_copy_discarded_for_new_ignore_rules_can_be_requested_again() {
    for task in [false, true] {
        let mut desk = Desk::new();
        let request = desk.saved_request();
        let key = if task { "earlier" } else { "peer 1" };
        desk.service.hold_pending_copies_for_test(true);
        assert_eq!(desk.order(1, request.clone(), task, None), None);
        until("a complete copy waiting for publication", || {
            desk.folders().iter().any(|name| name.starts_with(".preparing-"))
        });
        fs::write(desk.source.join(".gitignore"), "text\n").unwrap();
        desk.service.hold_pending_copies_for_test(false);
        let mut ended = Ended::new();
        desk.settle(&mut ended);
        assert!(said(&ended[key]).contains("changed"));
        desk.holds_only(&[]);
        assert_eq!(desk.order(1, request, task, None), None);
        let mut retried = Ended::new();
        desk.settle(&mut retried);
        let copy = retried[key].as_ref().unwrap();
        assert!(!at(copy).join("text").exists());
        assert_eq!(fs::read(desk.source.join("text")).unwrap(), b"later");
    }
}

fn during_saved_publication(desk: &mut Desk, task: bool, change: impl FnOnce(&mut Desk)) -> String {
    if !desk.source.join(".git").exists() {
        git(&desk.source, &["init", "-q", "-b", "main"]);
    }
    let admin = git(&desk.source, &["rev-parse", "--absolute-git-dir"]);
    let common = git(
        &desk.source,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let request = desk.saved_request();
    desk.sql(&format!(
        "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,project_id,project_state)
         SELECT 't-caller',harness_instance,harness_name,mode,'Caller',cwd,1,1,project_id,project_state
         FROM threads WHERE id='{PARENT}'"
    ));
    let Ok(CopyPlan::New { source, state }) = desk.service.recorded().copy_plan(&request) else {
        panic!("a new copy");
    };
    let mut source = if task { Desk::for_task(source) } else { source.into() };
    if let Some(task) = &mut source.task {
        task.parent = "t-caller".into();
        desk.prepares_for(&task.parent, 1, "work", 1, vec![ordered(&request.key)]);
        task.settings = crate::factory::describe(HarnessKind::ClaudeCode).settings_files;
    }
    let order = CopyOrder {
        request,
        source,
        state,
        launch: None,
        update: None,
        until: None,
    };
    assert!(desk.service.start_copy(Some(1), order).reply.is_none());
    until("the prepared copy to wait for its record", || {
        desk.folders().iter().any(|name| name.starts_with(".preparing-"))
    });
    let lock = Path::new(admin.trim_end()).join("index.lock");
    fs::write(&lock, "").unwrap();
    let mut ended = Ended::new();
    until("the copy to be recorded", || {
        desk.advance(&mut ended);
        desk.job("earlier").unwrap().saved.is_some()
    });
    let copy = desk.job("earlier").unwrap().saved.clone().unwrap();
    assert!(!at(&copy).exists());
    let objects = Path::new(common.trim_end()).join("objects");
    until("the final check to wait for the source index", || {
        fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .any(|entry| fs::read_link(entry.path()).is_ok_and(|path| path == objects))
    });
    change(desk);
    fs::remove_file(lock).unwrap();
    desk.settle(&mut ended);
    assert!(!at(&copy).exists(), "published despite a change during the index wait");
    desk.holds_only(&[]);
    assert_eq!(fs::read(desk.source.join("text")).unwrap(), b"later");
    said(&ended[if task { "earlier" } else { "peer 1" }]).to_owned()
}

#[test]
fn a_first_saved_copy_rechecks_access_after_waiting_for_the_git_index() {
    for task in [true, false] {
        let message = during_saved_publication(&mut Desk::new(), task, |desk| {
            let archived = desk.ask(&json!({"op":"archive","thread":PARENT,"archived":true}));
            assert_eq!(archived["reply"], "archived", "{archived}");
        });
        assert!(message.contains("recovery point"), "{message}");
    }
}

#[test]
fn a_saved_delegate_rechecks_its_settings_and_guards_after_waiting_for_the_git_index() {
    for changed in [".claude/settings.json", "scripts/guard.sh"] {
        let mut desk = Desk::new();
        fs::create_dir(desk.source.join(".claude")).unwrap();
        fs::create_dir(desk.source.join("scripts")).unwrap();
        let hooks = r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"scripts/guard.sh"}]}]}}"#;
        fs::write(desk.source.join(".claude/settings.json"), hooks).unwrap();
        fs::write(desk.source.join("scripts/guard.sh"), "allow").unwrap();
        let message = during_saved_publication(&mut desk, true, |desk| {
            let stricter = if changed.ends_with(".json") {
                r#"{"permissions":{"deny":["Bash(*)"]}}"#
            } else {
                "deny"
            };
            fs::write(desk.source.join(changed), stricter).unwrap();
        });
        assert!(message.contains(changed), "{message}");
    }
}

#[test]
fn a_saved_worktree_needs_its_git_marker_after_waiting_for_the_index() {
    for replace in [false, true] {
        let mut desk = Desk::new();
        let main = desk.dir.join("main");
        fs::create_dir(&main).unwrap();
        fs::rename(desk.source.join("text"), main.join("text")).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["add", "text"]);
        git(&main, &["commit", "-q", "-m", "first"]);
        git(
            &main,
            &["worktree", "add", "-q", "--detach", desk.source.to_str().unwrap()],
        );
        fs::write(desk.source.join(".gitignore"), "text\n").unwrap();
        let message = during_saved_publication(&mut desk, false, |desk| {
            let marker = desk.source.join(".git");
            fs::rename(&marker, desk.dir.join("marker")).unwrap();
            if replace {
                fs::write(marker, "gitdir: /missing\n").unwrap();
            }
        });
        assert!(message.contains("changed"), "{message}");
    }
}

fn wait_for_saved_copy(desk: &mut Desk, root: &CopyFolder, start: CopyStart) -> String {
    use crate::store::{Admission, BranchLimits, ChosenCopy, CopyRoot, DelegatePlan};
    use crowbar_protocol::lever::{DelegateAccess, DelegateRequest, LaunchCopy};
    desk.sql(&format!(
        "INSERT INTO turns(thread_id,turn_number,message,state,created_at) VALUES ('{PARENT}',2,'Go','working',2)"
    ));
    let request: DelegateRequest = serde_json::from_value(json!({
        "thread":PARENT,"turn":2,"key":"work","assignments":[{"instance":"fake","model":"example","effort":"high","brief":"Read the page."}]
    })).unwrap();
    let folder = CheckedFolder {
        cwd: root.path.clone(),
        identity: root.identity.clone(),
    };
    let waiting = DelegatePlan::Waits {
        access: DelegateAccess::Parent,
        mode: "ask-first".into(),
        tools: crate::store::DelegateTools::None,
        allowed: true,
        why: None,
        copy: Some(Box::new(ChosenCopy {
            options: LaunchCopy {
                start: Some(start),
                ..LaunchCopy::default()
            },
            root: CopyRoot {
                project: root.clone(),
                managed: None,
            },
            why: None,
        })),
    };
    let admission = Admission {
        by_person: true,
        limits: BranchLimits { levels: 4, active: 12 },
        project_limit: 0,
        now: 2,
    };
    let started = desk
        .service
        .record()
        .begin_group(
            &DelegateGroup::from(request),
            &folder,
            &[waiting],
            admission,
            &mut desk.log,
        )
        .unwrap();
    let task = started.receipt.tasks[0].task.clone();
    assert!(desk.service.recorded().due_task(&task).unwrap().is_some());
    desk.service.prepare_start(StartCopy {
        task: task.clone(),
        folder: folder.cwd,
        others_wrote: false,
        for_free_parent: false,
        slot: ordered("earlier"),
    });
    task
}

#[test]
fn a_discarded_delegate_cannot_record_or_publish_a_saved_copy() {
    let mut published = Vec::new();
    for waiting in [true, false] {
        for cancel in [None, Some(true), Some(false)] {
            let mut desk = Desk::new();
            let request = desk.saved_request();
            let Ok(CopyPlan::New { source, state }) = desk.service.recorded().copy_plan(&request) else {
                panic!("a new copy");
            };
            let task = if waiting {
                Some(wait_for_saved_copy(&mut desk, &source, request.start.clone()))
            } else {
                desk.prepares(1, "work", 1, vec![ordered("earlier")]);
                None
            };
            let order = CopyOrder {
                request,
                source: Desk::for_task(source),
                state,
                launch: None,
                update: None,
                until: None,
            };
            assert!(desk.service.start_copy(None, order).reply.is_none());
            let mut ended = Ended::new();
            let Some(after_record) = cancel else {
                desk.settle(&mut ended);
                let copy = ended["earlier"].as_ref().unwrap();
                desk.holds_only(&[copy]);
                assert_eq!(fs::read(at(copy).join("text")).unwrap(), b"original");
                continue;
            };
            if after_record {
                until("a recorded copy waiting for permission", || {
                    desk.advance(&mut ended);
                    desk.job("earlier").unwrap().saved.is_some()
                });
            }
            if let Some(task) = task {
                desk.service.record().cancel_waiting(&task).unwrap();
                assert!(desk.service.recorded().due_task(&task).unwrap().is_none());
            } else {
                desk.service.instances.on_peer_gone(1);
            }
            until("the decision on the saved copy", || {
                desk.advance(&mut ended);
                if !after_record {
                    assert!(desk.job("earlier").is_none_or(|job| job.saved.is_none()));
                }
                desk.job("earlier").is_none()
            });
            if ended["earlier"].is_ok() {
                published.push((waiting, after_record));
            } else {
                assert_eq!(ended["earlier"], Err(ProjectError::Cancelled));
                desk.holds_only(&[]);
            }
        }
    }
    assert!(
        published.is_empty(),
        "published without a caller (waiting, recorded): {published:?}"
    );
}

#[test]
fn a_recovery_point_must_still_belong_to_the_same_readable_turn_at_publication() {
    for change in [
        "UPDATE threads SET archived=1",
        "UPDATE recovery_points SET point='another'",
        "UPDATE threads SET project_id=NULL",
    ] {
        let mut desk = Desk::new();
        let request = desk.saved_request();
        assert_eq!(desk.order(1, request, true, None), None);
        assert_eq!(desk.order(2, desk.request("control"), false, None), None);
        desk.sql(change);
        let mut ended = Ended::new();
        desk.settle(&mut ended);
        assert!(said(&ended["earlier"]).contains("recovery point"), "{change}");
        let control = ended["peer 2"].as_ref().unwrap();
        desk.holds_only(&[control]);
        assert_eq!(fs::read(at(control).join("text")).unwrap(), b"later");
        assert_eq!(fs::read(desk.source.join("text")).unwrap(), b"later");
    }
}

#[derive(Clone, Copy)]
enum FirstCheck {
    Timeout,
    RulesChanged,
    RulesRestored,
    UnavailableRuleRemoved,
}

fn desk_in_copy() -> Desk {
    let mut desk = Desk::new();
    let copy: ProjectCopy = serde_json::from_value(desk.create("draft")["copy"].clone()).unwrap();
    let folders = crate::project::StartFolders::check(
        &copy.working.path,
        Path::new(&wire::default_cwd()),
        &desk.service.recorded().reserved_project_folders().unwrap(),
    )
    .unwrap();
    let db = rusqlite::Connection::open(desk.dir.join("state/lever.sqlite")).unwrap();
    db.execute(
        "UPDATE threads SET cwd=?1,copy_id=?2,project_id=?3,project_state='chosen',
            harness_instance='fake',session_instance='fake' WHERE id=?4",
        rusqlite::params![copy.working.path, copy.id, desk.project, PARENT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO thread_launches(thread,folder_identity,folder_fingerprint,configured_access,receipt)
         VALUES (?1,?2,?3,0,'{}')",
        rusqlite::params![PARENT, copy.working.identity, folders.fingerprint()],
    )
    .unwrap();
    desk
}

#[test]
fn retention_waits_for_a_deferred_settings_reload_before_starting_another_job() {
    let mut desk = Desk::new();
    let path = desk.dir.join("lever.json");
    let mut writer = SettingsManager::from_file(path.clone());
    let original = desk.service.instances.settings().clone();
    let mut finite = original.clone();
    finite.copy_retention = crowbar_protocol::lever::CopyRetention::OneDay;
    writer.save(finite).unwrap();
    desk.service.instances.settings = SettingsManager::from_file(path);
    let proof = desk.service.copy_removal_check();
    let held = proof.hold().unwrap();
    writer.save(original).unwrap();
    desk.service.settings_reloaded(&mut desk.log);
    assert!(desk.service.settings_reload_pending());
    drop(held);
    desk.service.on_wake(&mut desk.log);
    assert!(desk.service.copy_retention().is_forever());
    assert!(desk.service.removal_fds().next().is_none());
}

fn copy_review_during(desk: &mut Desk, change: &str) -> Value {
    let id = desk.rows().into_keys().next().unwrap();
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let started = desk
        .service
        .handle_request_from(90, true, false, Some(desk.person), &request, &mut desk.log);
    assert!(started.reply.is_none());
    desk.sql(change);
    desk.wait_for_reply(&request)
}

#[test]
fn copy_review_shows_a_title_that_arrived_during_inspection_but_rejects_a_later_rename() {
    let mut desk = desk_in_copy();
    let id = desk.rows().into_keys().next().unwrap();
    let draft = desk.copies().join(&id).join("draft");
    fs::write(&draft, "Keep this").unwrap();
    let review = copy_review_during(&mut desk, "UPDATE threads SET title='Book notes'");
    assert_eq!(review["reply"], "copy-review", "{review}");
    assert_eq!(
        review["copies"][0]["used_by"],
        json!({"thread":PARENT,"title":"Book notes"})
    );
    let confirm = |review: &Value| json!({"op":"remove-copies","confirmation":review["confirmation"]});
    desk.sql("UPDATE threads SET title='Another chapter'");
    assert_eq!(desk.ask(&confirm(&review))["code"], "refused");
    let current = copy_review_during(&mut desk, "UPDATE threads SET title='Final chapter'");
    let discard = desk.ask(&confirm(&current));
    assert_eq!(discard["discard"], true, "{discard}");
    assert_eq!(discard["copies"][0]["used_by"]["title"], "Final chapter");
    desk.sql("UPDATE threads SET title='New edition'");
    assert_eq!(desk.ask(&confirm(&discard))["code"], "refused");
    assert_eq!(fs::read(draft).unwrap(), b"Keep this");
}

#[test]
fn copy_review_rejects_a_new_thread_even_with_the_same_title() {
    let mut desk = desk_in_copy();
    let review = copy_review_during(
        &mut desk,
        "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at)
         SELECT 't-other',harness_instance,harness_name,mode,title,cwd,2,2 FROM threads WHERE id='t-parent';
         UPDATE threads SET copy_id=NULL,cwd='/work/Notes' WHERE id='t-parent'",
    );
    assert_eq!(review["code"], "refused", "{review}");
    assert!(review["confirmation"].is_null());
}

fn check_review_while_busy(mut desk: Desk, finish: impl FnOnce(&mut Desk)) {
    let id = desk.rows().into_keys().next().unwrap();
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let review = desk
        .service
        .handle_request_from(90, true, false, Some(desk.person), &request, &mut desk.log);
    finish(&mut desk);
    let reply = review.reply.expect("a busy copy must be refused before inspection");
    assert_eq!(reply["code"], "refused", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("command"), "{reply}");
    assert_eq!(desk.ask(&request)["reply"], "copy-review");
}

fn start_in_copy(desk: &mut Desk) -> crate::service::HarnessKey {
    let key = crate::service::HarnessKey::Thread(PARENT.into());
    let mut config = desk.service.resolve_launch_config("fake", None, &mut desk.log).unwrap();
    config.program = "sleep".into();
    config.args = vec!["30".into()];
    desk.service
        .ensure_harness_with_config(key.clone(), "fake", Some(config), &mut desk.log)
        .unwrap();
    key
}

#[test]
fn copy_review_waits_for_a_departing_harness() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let mut desk = desk_in_copy();
    let key = start_in_copy(&mut desk);
    desk.service
        .stop_harness_slot(&key, "after idle timeout", &mut desk.log);
    assert!(!desk.service.departing_pids_of(&key).is_empty());
    check_review_while_busy(desk, |desk| desk.service.kill_departures_of(&key, &mut desk.log));
}

fn recovered_command(mut desk: Desk, running_at_restart: bool) -> (Desk, PathBuf, std::process::Child) {
    let root = desk.dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    desk.service.set_cgroup_root_for_test(root.clone(), &mut desk.log);
    let group = desk.service.place_thread_for_test(PARENT).unwrap();
    let job = group.join("job");
    fs::create_dir(&job).unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    let mut child = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    let place = || {
        fs::write(job.join("cgroup.procs"), child.id().to_string()).unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    };
    if running_at_restart {
        place();
    }
    desk.restart();
    let mut recovered = crate::cgroup::CgroupManager::init(root, &mut desk.log);
    let owners = desk.service.store.project_action_owners().unwrap();
    desk.service
        .store
        .recover_groups(|saved| recovered.recover_work(&owners, saved))
        .unwrap();
    desk.service.set_cgroups(recovered);
    assert_eq!(desk.service.cgroups.retired(PARENT), running_at_restart);
    if !running_at_restart {
        place();
    }
    assert!(child.try_wait().unwrap().is_none());
    (desk, group, child)
}

fn finish_command(group: &Path, mut child: std::process::Child) {
    child.wait().unwrap();
    fs::write(group.join("job/cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
}

#[test]
fn copy_review_waits_for_a_command_in_a_thread_group_after_restart() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    for running_at_restart in [false, true] {
        let (desk, group, child) = recovered_command(desk_in_copy(), running_at_restart);
        check_review_while_busy(desk, |_| finish_command(&group, child));
    }
}

#[test]
fn copy_review_waits_for_a_command_when_nested_membership_is_unreadable() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = recovered_command(desk_in_copy(), true);
    fs::remove_file(group.join("job/cgroup.procs")).unwrap();
    check_review_while_busy(desk, |_| finish_command(&group, child));
}

fn draining_action(desk: Desk, restart: bool) -> (Desk, PathBuf, std::process::Child) {
    draining_copy_action(desk, restart, None)
}

fn original_folder_thread(desk: &Desk, thread: &str) {
    let db = rusqlite::Connection::open(desk.dir.join("state/lever.sqlite")).unwrap();
    db.execute(
        "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,project_id,project_state,created_at,updated_at)
         SELECT ?1,harness_instance,harness_name,mode,'Original',?2,project_id,project_state,2,2 FROM threads WHERE id=?3",
        rusqlite::params![thread, desk.source.to_str().unwrap(), PARENT],
    )
    .unwrap();
    assert!(desk.service.recorded().copy_for_thread(thread).unwrap().is_none());
}

fn draining_copy_action(mut desk: Desk, restart: bool, thread: Option<&str>) -> (Desk, PathBuf, std::process::Child) {
    if let Some(thread) = thread {
        original_folder_thread(&desk, thread);
    }
    let id = desk.rows().into_keys().next().unwrap();
    let copy = desk.service.recorded().managed_copy(&desk.project, &id).unwrap();
    let root = desk.dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    desk.service.set_cgroup_root_for_test(root.clone(), &mut desk.log);
    let action = serde_json::from_value(json!({"id":"check","name":"Check","command":"cat"})).unwrap();
    let script = desk
        .service
        .project_command(
            desk.project.clone(),
            action,
            copy.source.clone(),
            Some(copy),
            thread.map(str::to_owned),
            false,
        )
        .ok()
        .unwrap();
    let project = root.join("threads/.projects").join(&desk.project);
    let group = if let Some(thread) = thread {
        let parent = project.join(thread);
        fs::write(parent.join("cgroup.procs"), "").unwrap();
        fs::write(parent.join("cgroup.events"), "populated 1\n").unwrap();
        let action = parent.join("project-action");
        fs::create_dir_all(&action).unwrap();
        action
    } else {
        project.join(&script.run.run_id)
    };
    let child = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    fs::write(group.join("cgroup.procs"), child.id().to_string()).unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    drop(script);
    if restart {
        recover_actions(&mut desk, Some(root));
        assert_eq!(fs::read_to_string(group.join("cgroup.kill")).unwrap(), "1\n");
    }
    (desk, group, child)
}

fn recover_actions(desk: &mut Desk, root: Option<PathBuf>) {
    desk.restart();
    let mut recovered = match root {
        Some(path) => crate::cgroup::CgroupManager::init(path, &mut desk.log),
        None => crate::cgroup::CgroupManager::disabled(),
    };
    let owners = desk.service.store.project_action_owners().unwrap();
    desk.service
        .store
        .recover_groups(|saved| recovered.recover_work(&owners, saved))
        .unwrap();
    desk.service.set_cgroups(recovered);
}

fn finish_action(group: &Path, mut child: std::process::Child) {
    child.wait().unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
}

#[test]
fn copy_review_waits_for_a_draining_standalone_action() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = draining_action(desk_in_copy(), false);
    check_review_while_busy(desk, |_| finish_action(&group, child));
}

#[test]
fn copy_review_waits_for_a_draining_standalone_action_after_restart() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = draining_action(desk_in_copy(), true);
    check_review_while_busy(desk, |_| finish_action(&group, child));
}

#[test]
fn copy_review_waits_for_a_draining_standalone_action_when_the_group_root_is_unavailable() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_action(desk_in_copy(), false);
    recover_actions(&mut desk, None);
    check_review_while_busy(desk, |desk| {
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        finish_action(&group, child);
        let root = desk.dir.join("groups");
        recover_actions(desk, Some(root));
    });
}

#[test]
fn copy_review_can_still_inspect_a_sibling_while_an_action_drains() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_action(desk_in_copy(), true);
    let other = desk.create("other");
    let id = other["copy"]["id"].as_str().unwrap();
    let review = desk.ask(&json!({"op":"review-copies","type":"copy","project":desk.project,"id":id}));
    finish_action(&group, child);
    assert_eq!(review["reply"], "copy-review", "{review}");
}

fn expired_copy() -> Desk {
    let mut desk = desk_in_copy();
    let id = desk.rows().into_keys().next().unwrap();
    let path = desk.copies().join(&id);
    fs::write(path.join("note"), "saved").unwrap();
    let mut integrate = |action| desk.ask(&json!({"op":"integrate-copies","project":desk.project,"action":action}));
    let compared = integrate(json!({"type":"compare","copies":[id]}));
    let selected = json!([compared["changes"][0]["id"]]);
    let preview = integrate(json!({"type":"preview","copies":[id],"selected":selected}));
    let receipt = integrate(json!({"type":"apply","copies":[id],"selected":selected,"preview":preview["digest"]}));
    assert_eq!(receipt["state"], "applied", "{compared} {preview} {receipt}");
    let db = rusqlite::Connection::open(desk.dir.join("state/recovery.db")).unwrap();
    db.execute_batch(
        "UPDATE integrations SET receipt=json_set(receipt,'$.at',unixepoch()-8*86400);
        UPDATE points SET at=(SELECT receipt->>'$.at' FROM integrations) WHERE id IN (SELECT point FROM integrations)
        OR parent IN (SELECT point FROM integrations);",
    )
    .unwrap();
    drop(db);
    desk
}

fn check_retention_while_busy(
    mut desk: Desk,
    mut child: std::process::Child,
    finish: impl FnOnce(std::process::Child),
) {
    let path = desk.copies().join(desk.rows().into_keys().next().unwrap());
    let mut retain = |expected, retention| {
        let result = desk.ask(&json!({"op":"set-copy-retention","expected":expected,"retention":retention}));
        assert_eq!(result["reply"], "ok", "{result}");
        until("the retention check", || {
            desk.service.on_wake(&mut desk.log);
            desk.service.next_copy_retention().is_some_and(|wait| !wait.is_zero())
        });
    };
    retain("forever", "one-day");
    assert!(child.try_wait().unwrap().is_none());
    assert!(path.is_dir(), "removed a copy while its command was running");
    finish(child);
    retain("one-day", "seven-days");
    assert!(!path.exists(), "the finished command still kept its copy");
}

#[test]
fn copy_retention_waits_for_a_command_when_nested_membership_is_unreadable() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = recovered_command(expired_copy(), true);
    fs::remove_file(group.join("job/cgroup.procs")).unwrap();
    check_retention_while_busy(desk, child, |child| finish_command(&group, child));
}

#[test]
fn copy_retention_waits_for_a_draining_standalone_action() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = draining_action(expired_copy(), false);
    check_retention_while_busy(desk, child, |child| finish_action(&group, child));
}

#[test]
fn copy_retention_waits_for_a_draining_standalone_action_after_restart() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = draining_action(expired_copy(), true);
    check_retention_while_busy(desk, child, |child| finish_action(&group, child));
}

#[test]
fn machine_activity_stops_a_worker_first_seen_after_empty_group_recovery() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), false);
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let mut inspect = |query| desk.ask(&json!({"op":"inspect-activity","request":1,"query":query}))["report"].clone();
    let machine = inspect(json!({"action":"read"}));
    let row: crowbar_protocol::lever::ActivityThread = serde_json::from_value(machine["threads"][0].clone()).unwrap();
    assert_eq!(row.thread, PARENT);
    assert_eq!(row.processes.iter().map(|p| p.pid).collect::<Vec<_>>(), [child.id()]);
    let preview = inspect(json!({"action":"preview","thread":PARENT}));
    assert_eq!(preview["view"], "preview", "{preview} {row:?}");
    assert_eq!(row.state(), crowbar_protocol::lever::ActivityState::Finished, "{row:?}");
    assert!(row.retired && row.can_stop());
    assert_eq!(preview["targets"][0]["background_processes"], 1);
    assert!(fs::read(&kill).unwrap().is_empty());
    let stop = inspect(json!({"action":"stop","thread":PARENT,"preview":preview["preview"]}));
    assert_eq!(stop["view"], "stopped", "{stop}");
    assert_eq!(fs::read_to_string(kill).unwrap(), "1\n");
    finish_command(&group, child);
    assert_eq!(desk.service.place_thread_for_test(PARENT).unwrap(), group);
}

#[test]
fn machine_activity_stop_finds_a_late_worker_before_any_inspection() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), false);
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let reply = desk.ask(&json!({"op":"stop","thread":PARENT}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(fs::read_to_string(kill).unwrap(), "1\n");
    finish_command(&group, child);
}

#[test]
fn machine_activity_stop_all_finds_a_late_worker_before_any_inspection() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), false);
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let reply = desk.ask(&json!({"op":"stop-all"}));
    let sent = fs::read_to_string(&kill).unwrap();
    finish_command(&group, child);
    assert_eq!(reply["stopped"], json!([PARENT]), "{reply} {sent:?}");
    assert_eq!(sent, "1\n");
}

#[test]
fn machine_activity_previews_an_unknown_count_only_for_a_verified_populated_group() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), true);
    fs::remove_file(group.join("job/cgroup.procs")).unwrap();
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let mut inspect = |query| desk.ask(&json!({"op":"inspect-activity","request":1,"query":query}))["report"].clone();
    let before = inspect(json!({"action":"read"}));
    let preview = inspect(json!({"action":"preview","thread":PARENT}));
    let row: crowbar_protocol::lever::ActivityThread = serde_json::from_value(before["threads"][0].clone()).unwrap();
    assert!(row.retired && row.can_stop() && row.working, "{row:?} {preview}");
    assert!(row.processes.is_empty());
    assert_eq!(preview["view"], "preview", "{preview}");
    let target: crowbar_protocol::lever::StopTarget = serde_json::from_value(preview["targets"][0].clone()).unwrap();
    assert!(target.effects().contains("count unknown"), "{target:?}");
    assert!(fs::read(&kill).unwrap().is_empty());
    let stop = inspect(json!({"action":"stop","thread":PARENT,"preview":preview["preview"]}));
    let sent = fs::read_to_string(&kill).unwrap();
    finish_command(&group, child);
    assert_eq!(stop["view"], "stopped", "{stop}");
    assert_eq!(sent, "1\n");
    fs::remove_file(group.join("job/cgroup.procs")).unwrap();
    let after = inspect(json!({"action":"read"}));
    let row: crowbar_protocol::lever::ActivityThread = serde_json::from_value(after["threads"][0].clone()).unwrap();
    assert!(!row.can_stop() && !row.working, "{row:?}");
}

#[test]
fn machine_activity_direct_stop_of_unreadable_work_in_a_verified_group() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), true);
    fs::remove_file(group.join("job/cgroup.procs")).unwrap();
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let reply = desk.ask(&json!({"op":"stop","thread":PARENT}));
    let sent = fs::read_to_string(&kill).unwrap();
    finish_command(&group, child);
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(sent, "1\n", "{reply}");
}

#[test]
fn machine_activity_does_not_stop_a_replacement_when_the_process_count_is_unknown() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), true);
    fs::remove_file(group.join("job/cgroup.procs")).unwrap();
    let mut inspect = |query| desk.ask(&json!({"op":"inspect-activity","request":1,"query":query}))["report"].clone();
    let preview = inspect(json!({"action":"preview","thread":PARENT}));
    assert_eq!(preview["view"], "preview", "{preview}");
    let moved = group.with_file_name("older");
    fs::rename(&group, &moved).unwrap();
    fs::create_dir(&group).unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let stopped = inspect(json!({"action":"stop","thread":PARENT,"preview":preview["preview"]}));
    finish_command(&moved, child);
    assert_eq!(stopped["view"], "unavailable", "{stopped}");
    assert!(fs::read(&kill).unwrap().is_empty());
}

#[test]
fn machine_activity_keeps_a_late_worker_separate_when_a_new_session_starts_first() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), false);
    let next = desk.service.place_thread_for_test(PARENT).unwrap();
    assert_eq!(next.parent(), Some(group.as_path()));
    assert_eq!(desk.service.retirement(PARENT).confirmed().unwrap().1, Some(1));
    finish_command(&group, child);
}

#[test]
fn project_budgets_retry_a_limit_change_after_membership_recovers_without_a_new_start() {
    deferred_limits(false);
}

#[test]
fn project_budgets_drop_a_deferred_limit_if_the_project_directory_was_replaced() {
    deferred_limits(true);
}

fn deferred_limits(replaced: bool) {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, mut child) = recovered_command(desk_in_copy(), true);
    let project = group.parent().unwrap();
    let cpu = project.join("cpu.max");
    let memory = project.join("memory.max");
    let procs = project.join("cgroup.procs");
    fs::write(&cpu, "max 100000\n").unwrap();
    fs::write(&memory, "max\n").unwrap();
    fs::remove_file(&procs).unwrap();
    let set = json!({"op":"set-delegation","expected":{},"delegation":{"resources":{
        "cpu_percent":{"default":{"maximum":75}},
        "memory_mib":{"projects":{(desk.project.clone()):{"maximum":128}}}
    }}});
    let saved = desk.ask(&set);
    assert_eq!(saved["reply"], "ok", "{saved}");
    desk.service.on_wake(&mut desk.log);
    assert_eq!(fs::read_to_string(&cpu).unwrap(), "max 100000\n");
    assert_eq!(fs::read_to_string(&memory).unwrap(), "max\n");
    let mut newer = set.clone();
    newer["expected"] = set["delegation"].clone();
    newer["delegation"]["resources"]["cpu_percent"]["default"]["maximum"] = json!(60);
    let saved = desk.ask(&newer);
    assert_eq!(saved["reply"], "ok", "{saved}");
    let wait = desk.service.next_process_check().expect("retry the limit change");
    assert!(wait <= Duration::from_secs(1));
    assert!((0..=1000).contains(&desk.service.poll_timeout_ms()));
    std::thread::sleep(wait);
    desk.service.on_wake(&mut desk.log);
    assert_eq!(fs::read_to_string(&cpu).unwrap(), "max 100000\n");
    assert_eq!(fs::read_to_string(&memory).unwrap(), "max\n");
    let earlier = desk.dir.join("earlier");
    if replaced {
        fs::rename(project, &earlier).unwrap();
        fs::create_dir(project).unwrap();
        fs::write(&cpu, "80000 100000\n").unwrap();
        fs::write(&memory, "max\n").unwrap();
    }
    fs::write(procs, "").unwrap();
    std::thread::sleep(desk.service.next_process_check().unwrap());
    desk.service.on_wake(&mut desk.log);
    assert!(desk.service.next_process_check().is_none());
    assert!(child.try_wait().unwrap().is_none());
    if replaced {
        assert_eq!(fs::read_to_string(cpu).unwrap(), "80000 100000\n");
        assert_eq!(fs::read_to_string(memory).unwrap(), "max\n");
        assert_eq!(fs::read_to_string(earlier.join("cpu.max")).unwrap(), "max 100000\n");
        finish_command(&earlier.join(PARENT), child);
    } else {
        assert_eq!(fs::read_to_string(cpu).unwrap(), "60000 100000\n");
        assert_eq!(fs::read_to_string(memory).unwrap(), "134217728\n");
        finish_command(&group, child);
    }
}

fn command_in_copy(desk: &mut Desk) -> std::process::Child {
    let child = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    desk.service
        .cgroups
        .record_fallback_process(PARENT, child.id(), crate::sys::start_time(child.id()).unwrap());
    child
}

#[test]
fn copy_review_waits_for_a_command_still_in_the_folder_after_thread_deletion() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let mut desk = desk_in_copy();
    let id = desk.rows().into_keys().next().unwrap();
    let path = desk.copies().join(&id);
    let mut command = Command::new("cat")
        .current_dir(&path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deleted = desk.service.delete_record(PARENT, None, &mut desk.log);
    assert_eq!(
        serde_json::to_value(deleted.reply.unwrap()).unwrap()["reply"],
        "deleted"
    );
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let review = desk.ask(&request);
    assert!(command.try_wait().unwrap().is_none());
    command.wait().unwrap();
    assert_eq!(review["code"], "refused", "{review}");
    assert!(review["message"].as_str().unwrap().contains("command"), "{review}");
    assert_eq!(desk.ask(&request)["reply"], "copy-review");
}

#[test]
fn copy_review_waits_for_a_command_before_its_first_scan() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let mut desk = desk_in_copy();
    let key = start_in_copy(&mut desk);
    desk.service.begin_process_tracking(PARENT, 1);
    let mut child = command_in_copy(&mut desk);
    check_review_while_busy(desk, |desk| {
        child.wait().unwrap();
        desk.service.kill_slot(&key, "after the command ended", &mut desk.log);
        desk.service.cgroups.forget_reaped_groups();
    });
}

#[test]
fn copy_review_waits_for_the_end_of_a_stopping_group() {
    use crate::sys;
    if !sys::in_reaper_test() {
        return;
    }
    let mut desk = desk_in_copy();
    let mut child = command_in_copy(&mut desk);
    let pass = sys::cleanup_pass();
    sys::REFUSE_SIGNALS_TO.set(Some(child.id()));
    desk.service.end_thread_slot(PARENT, "on thread archive", &mut desk.log);
    sys::REFUSE_SIGNALS_TO.set(None);
    drop(pass);
    assert!(desk.service.next_departure_wait().is_some());
    assert!(child.try_wait().unwrap().is_none());
    check_review_while_busy(desk, |desk| {
        child.wait().unwrap();
        desk.service.finish_fallback_kills();
        desk.service.cgroups.forget_reaped_groups();
    });
}

fn finish_automatic_check(service: &mut Service) -> CheckedStart {
    let mut ready = Vec::new();
    until("the automatic check", || {
        ready.extend(service.checked_projects());
        !ready.is_empty()
    });
    let (_, ProjectCheck::Automatic { start, .. }, result) = ready.pop().unwrap() else {
        panic!("expected a copy check")
    };
    CheckedStart { start, result }
}

fn automatic_copy_check(work: impl Fn() -> AutomaticWork<'static>, change: FirstCheck) {
    let mut desk = desk_in_copy();
    let service = &mut desk.service;
    if matches!(change, FirstCheck::UnavailableRuleRemoved) {
        let old = desk.dir.join("Old");
        fs::create_dir(&old).unwrap();
        let mut settings = service.instances.settings().clone();
        settings
            .project_delegation
            .push(crowbar_protocol::lever::ProjectDelegation {
                folder: old.to_str().unwrap().into(),
                allowed: BTreeSet::from(["fake".into()]),
            });
        service.instances.save_settings(settings).unwrap();
        fs::remove_dir(old).unwrap();
    }
    for first in [true, false] {
        assert!(matches!(
            service.automatic_folder(PARENT, work(), &[]),
            StartFolder::Checking
        ));
        let timeout = first && matches!(change, FirstCheck::Timeout);
        if timeout {
            service.instances.projects.last_mut().unwrap().deadline = Instant::now();
        }
        let CheckedStart { start, result } = finish_automatic_check(service);
        assert_eq!(result.unanswered, timeout);
        if first && matches!(change, FirstCheck::UnavailableRuleRemoved) {
            assert!(result.matches().is_none());
            let mut settings = service.instances.settings().clone();
            settings.project_delegation.clear();
            service.instances.save_settings(settings).unwrap();
        } else if first && !timeout {
            let mut settings = service.instances.settings().clone();
            settings
                .project_delegation
                .push(crowbar_protocol::lever::ProjectDelegation {
                    folder: desk.source.to_str().unwrap().into(),
                    allowed: BTreeSet::from(["fake".into()]),
                });
            service.instances.save_settings(settings).unwrap();
            if matches!(change, FirstCheck::RulesRestored) {
                let mut settings = service.instances.settings().clone();
                settings.project_delegation.clear();
                service.instances.save_settings(settings).unwrap();
            }
        }
        let status = service.automatic_folder(PARENT, work(), &[CheckedStart { start, result }]);
        if first {
            assert!(matches!(status, StartFolder::Retry));
        } else {
            assert!(matches!(status, StartFolder::Ready(Some(_))));
        }
    }
}

#[test]
fn a_report_rechecks_the_copy_after_the_first_check_times_out() {
    for group in [None, Some("held")] {
        automatic_copy_check(|| AutomaticWork::Results(group), FirstCheck::Timeout);
    }
}

#[test]
fn private_input_rechecks_the_copy_after_the_first_check_times_out() {
    for steering in [false, true] {
        automatic_copy_check(|| AutomaticWork::Delivery { steering }, FirstCheck::Timeout);
    }
}

#[test]
fn a_copy_rechecks_delegation_rules_that_changed_during_the_check() {
    for change in [FirstCheck::RulesChanged, FirstCheck::RulesRestored] {
        automatic_copy_check(|| AutomaticWork::Results(None), change);
        automatic_copy_check(|| AutomaticWork::Results(Some("held")), change);
        automatic_copy_check(|| AutomaticWork::Delivery { steering: false }, change);
    }
}

#[test]
fn a_report_retries_after_an_unavailable_rule_is_removed() {
    automatic_copy_check(|| AutomaticWork::Results(None), FirstCheck::UnavailableRuleRemoved);
}

#[test]
fn private_input_retries_after_an_unavailable_rule_is_removed() {
    for steering in [false, true] {
        automatic_copy_check(
            || AutomaticWork::Delivery { steering },
            FirstCheck::UnavailableRuleRemoved,
        );
    }
}

enum SettingsChange {
    Invalid,
    Moved,
    Linked,
    Dangling,
}

fn report_while_settings_change(change: SettingsChange) {
    let mut desk = desk_in_copy();
    let service = &mut desk.service;
    let path = desk.dir.join("lever.json");
    let backup = desk.dir.join("lever.json.bak");
    let linked = matches!(change, SettingsChange::Linked | SettingsChange::Dangling);
    let file = if linked {
        symlink("active.json", &path).unwrap();
        desk.dir.join("active.json")
    } else {
        path.clone()
    };
    let mut writer = SettingsManager::from_file(file.clone());
    writer.save(service.instances.settings().clone()).unwrap();
    service.instances.settings = SettingsManager::from_file(path);
    let report = || AutomaticWork::Results(None);
    assert!(matches!(
        service.automatic_folder(PARENT, report(), &[]),
        StartFolder::Checking
    ));
    let checked = finish_automatic_check(service);
    match change {
        SettingsChange::Moved => fs::rename(&file, &backup).unwrap(),
        SettingsChange::Dangling => fs::remove_file(&file).unwrap(),
        _ => fs::write(&file, "{").unwrap(),
    }
    service.settings_changed(&mut desk.log);
    assert!(
        service.instances.settings() == writer.settings(),
        "keep the last good settings"
    );
    let status = service.automatic_folder(PARENT, report(), &[checked]);
    let next = service.automatic_folder(PARENT, report(), &[]);
    assert!(service.instances.projects.is_empty(), "no repeated copy checks");
    assert!(matches!(status, StartFolder::Checking), "wait for the settings file");
    assert!(matches!(next, StartFolder::Checking));
    if matches!(change, SettingsChange::Moved) {
        fs::rename(&backup, &file).unwrap();
    } else {
        assert!(service.instances.settings_error().is_some());
        let mut settings = writer.settings().clone();
        if linked {
            settings
                .project_delegation
                .push(crowbar_protocol::lever::ProjectDelegation {
                    folder: desk.source.to_str().unwrap().into(),
                    allowed: BTreeSet::from(["opencode".into()]),
                });
        }
        writer.save(settings).unwrap();
    }
    service.settings_changed(&mut desk.log);
    assert!(service.instances.settings_error().is_none());
    assert!(matches!(
        service.automatic_folder(PARENT, report(), &[]),
        StartFolder::Checking
    ));
    let checked = finish_automatic_check(service);
    let status = service.automatic_folder(PARENT, report(), &[checked]);
    if linked {
        assert!(matches!(status, StartFolder::Denied));
    } else {
        assert!(matches!(status, StartFolder::Ready(Some(_))));
    }
}

#[test]
fn a_copy_report_waits_for_readable_settings_without_starting_more_folder_checks() {
    report_while_settings_change(SettingsChange::Invalid);
}

#[test]
fn a_copy_report_waits_while_the_settings_file_is_moved_away() {
    report_while_settings_change(SettingsChange::Moved);
}

#[test]
fn a_copy_report_waits_for_the_new_limits_in_a_linked_settings_file() {
    report_while_settings_change(SettingsChange::Linked);
}

#[test]
fn a_copy_report_waits_when_the_linked_settings_file_disappears() {
    report_while_settings_change(SettingsChange::Dangling);
}

fn copy_report_check(service: &mut Service) -> StartFolder {
    let report = || AutomaticWork::Results(None);
    let start = service.automatic_folder(PARENT, report(), &[]);
    if service.instances.projects.is_empty() {
        return start;
    }
    let checked = finish_automatic_check(service);
    service.automatic_folder(PARENT, report(), &[checked])
}

fn restricted_copy() -> (Desk, LeverSettings) {
    let desk = desk_in_copy();
    desk.sql(&format!(
        "UPDATE threads SET harness_instance='opencode',session_instance='opencode' WHERE id='{PARENT}'"
    ));
    let mut settings = LeverSettings::default();
    settings
        .project_delegation
        .push(crowbar_protocol::lever::ProjectDelegation {
            folder: desk.source.to_str().unwrap().into(),
            allowed: BTreeSet::new(),
        });
    (desk, settings)
}

#[test]
fn a_copy_report_keeps_its_limits_when_a_moved_settings_link_is_edited_at_the_target() {
    let (mut desk, denied) = restricted_copy();
    let path = desk.dir.join("lever.json");
    let backup = desk.dir.join("lever.json.bak");
    let mut writer = SettingsManager::from_file(desk.dir.join("active.json"));
    writer.save(denied.clone()).unwrap();
    symlink("active.json", &path).unwrap();
    let service = &mut desk.service;
    service.instances.settings = SettingsManager::from_file(path.clone());
    assert!(matches!(copy_report_check(service), StartFolder::Denied));
    fs::rename(&path, &backup).unwrap();
    writer.save(LeverSettings::default()).unwrap();
    service.settings_changed(&mut desk.log);
    let status = copy_report_check(service);
    assert!(
        !matches!(status, StartFolder::Ready(_)),
        "lost the original folder's denial"
    );
    assert!(matches!(status, StartFolder::Checking));
    assert_eq!(service.project_delegation(), denied.project_delegation);
    writer.save(denied).unwrap();
    fs::rename(&backup, &path).unwrap();
    service.settings_changed(&mut desk.log);
    assert!(matches!(copy_report_check(service), StartFolder::Denied));
    writer.save(LeverSettings::default()).unwrap();
    service.settings_changed(&mut desk.log);
    assert!(matches!(copy_report_check(service), StartFolder::Ready(Some(_))));
}

#[test]
fn a_copy_report_keeps_tracking_settings_after_a_directory_link_changes() {
    let (mut desk, denied) = restricted_copy();
    let path = desk.dir.join("lever.json");
    let current = desk.dir.join("current");
    let mut first = SettingsManager::from_file(desk.dir.join("one/settings"));
    let mut second = SettingsManager::from_file(desk.dir.join("two/settings"));
    first.save(LeverSettings::default()).unwrap();
    second.save(LeverSettings::default()).unwrap();
    symlink("one", &current).unwrap();
    symlink("current/settings", &path).unwrap();
    let service = &mut desk.service;
    service.instances.settings = SettingsManager::from_file(path);
    assert!(matches!(copy_report_check(service), StartFolder::Ready(Some(_))));
    symlink("two", desk.dir.join("next")).unwrap();
    fs::rename(desk.dir.join("next"), &current).unwrap();
    service.settings_changed(&mut desk.log);
    second.save(denied).unwrap();
    service.settings_changed(&mut desk.log);
    assert!(
        matches!(copy_report_check(service), StartFolder::Denied),
        "missed the new directory's rule"
    );
}

#[test]
fn a_copy_report_rechecks_the_rules_when_access_to_the_settings_folder_returns() {
    use std::os::unix::fs::PermissionsExt;

    for file in ["lever.json", "nested/lever.json"] {
        let (mut desk, denied) = restricted_copy();
        let folder = desk.dir.join("config");
        let path = folder.join(file);
        let mut writer = SettingsManager::from_file(path.clone());
        writer.save(LeverSettings::default()).unwrap();
        let service = &mut desk.service;
        service.instances.settings = SettingsManager::from_file(path.clone());
        assert!(matches!(copy_report_check(service), StartFolder::Ready(Some(_))));
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
        service.settings_changed(&mut desk.log);
        if fs::read(&path).is_err() {
            assert!(service.instances.settings_error().is_some(), "{file}");
            assert!(matches!(copy_report_check(service), StartFolder::Checking));
        }
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        service.settings_changed(&mut desk.log);
        assert!(
            service.instances.settings_error().is_none(),
            "missed access returning to {file}"
        );
        assert!(matches!(copy_report_check(service), StartFolder::Ready(Some(_))));
        writer.save(denied).unwrap();
        service.settings_changed(&mut desk.log);
        assert!(matches!(copy_report_check(service), StartFolder::Denied), "{file}");
    }
}

#[test]
fn a_copy_report_follows_nested_settings_when_a_linked_folder_is_replaced() {
    let (mut desk, denied) = restricted_copy();
    let path = desk.dir.join("lever.json");
    let mut writer = SettingsManager::from_file(desk.dir.join("one/config/settings"));
    writer.save(LeverSettings::default()).unwrap();
    SettingsManager::from_file(desk.dir.join("next/config/settings"))
        .save(LeverSettings::default())
        .unwrap();
    symlink("one", desk.dir.join("current")).unwrap();
    symlink("current/config/settings", &path).unwrap();
    let service = &mut desk.service;
    service.instances.settings = SettingsManager::from_file(path);
    assert!(matches!(copy_report_check(service), StartFolder::Ready(Some(_))));
    fs::rename(desk.dir.join("one"), desk.dir.join("old")).unwrap();
    fs::rename(desk.dir.join("next"), desk.dir.join("one")).unwrap();
    service.settings_changed(&mut desk.log);
    assert!(matches!(copy_report_check(service), StartFolder::Ready(Some(_))));
    writer.save(denied).unwrap();
    service.settings_changed(&mut desk.log);
    assert!(
        matches!(copy_report_check(service), StartFolder::Denied),
        "missed the new folder's rule"
    );
}

#[test]
fn three_copies_for_one_request_and_one_of_the_persons_are_made_at_once_and_each_is_whole() {
    let mut desk = Desk::new();
    let source = desk.source.clone();
    let outside = desk.dir.join("outside");
    fs::write(&outside, "elsewhere").unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    fs::create_dir(source.join("odd\nname")).unwrap();
    fs::write(source.join("odd\nname/-page \"two\""), "committed").unwrap();
    fs::write(source.join("staged"), "before").unwrap();
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "-m", "First"]);
    fs::write(source.join("staged"), "staged").unwrap();
    git(&source, &["add", "staged"]);
    fs::write(source.join("text"), "edited").unwrap();
    fs::write(source.join("idea"), "untracked").unwrap();
    symlink(&outside, source.join("link")).unwrap();
    fs::write(source.join(".git/index.lock"), "").unwrap();
    let mut before = files(&source, true);
    for key in ["one", "two", "three"] {
        desk.give(1, key);
    }
    let own = desk.request("own");
    assert_eq!(desk.order(2, own, false, None), None);
    let fifth = desk.request("fifth");
    assert_eq!(
        desk.order(3, fifth, false, None).unwrap()["message"],
        "Four project copies are in progress. Try again shortly."
    );
    assert_eq!((desk.running(false), desk.running(true)), (4, 3));
    assert_eq!(desk.service.copy_fds().count(), 4);
    let archive = json!({"op":"archive-project","project":desk.project,"preview":true});
    assert_ne!(desk.ask(&archive)["code"], Value::Null);
    fs::remove_file(source.join(".git/index.lock")).unwrap();
    before.remove(Path::new(".git/index.lock"));
    let mut ended = Ended::new();
    let saved = |desk: &Desk| desk.service.instances.copies.iter().all(|job| job.saved.is_some());
    until("all four are saved", || {
        for job in &desk.service.instances.copies {
            assert!(job.saved.is_none() || !desk.rows().is_empty());
        }
        desk.advance(&mut ended);
        saved(&desk) || !ended.is_empty()
    });
    if ended.is_empty() {
        let keys = desk.service.pending_copy_keys(&desk.project).len();
        assert_eq!((keys, desk.rows().len()), (4, 4));
        let pending = desk.service.pending_copy_keys(&desk.project);
        let listed = desk.service.recorded().project_copies(
            &crowbar_protocol::lever::ProjectCopies {
                project: desk.project.clone(),
                id: None,
                before: None,
            },
            &pending,
            true,
        );
        assert!(listed.unwrap().copies.is_empty());
    }
    desk.settle(&mut ended);
    let copies: Vec<_> = ended.values().map(|copy| copy.as_ref().unwrap().as_ref()).collect();
    assert_eq!(copies.len(), 4);
    let mut expected = files(&source, false);
    assert!(expected.remove(Path::new("link")).is_some());
    for copy in &copies {
        assert_eq!(files(at(copy), false), expected);
        assert_eq!(git(at(copy), &["diff", "--cached", "--name-only"]), "staged\n");
    }
    let branches: BTreeSet<_> = copies.iter().map(|copy| &copy.git.as_ref().unwrap().branch).collect();
    assert_eq!(branches.len(), 4);
    fs::write(at(copies[0]).join("text"), "changed in one").unwrap();
    for copy in &copies[1..] {
        assert_eq!(files(at(copy), false), expected);
    }
    assert_eq!(files(&source, true), before);
    desk.holds_only(&copies);
}

#[derive(Clone, Copy, Debug)]
enum Turn {
    Person,
    Task,
    Gone(usize),
    Advance,
}

fn turn() -> impl Strategy<Value = Turn> {
    prop_oneof![
        2 => Just(Turn::Person),
        4 => Just(Turn::Task),
        1 => (0..12usize).prop_map(Turn::Gone),
        3 => Just(Turn::Advance),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn at_most_four_copies_are_made_at_once_three_of_them_for_delegates_and_each_order_ends_once(
        turns in prop::collection::vec(turn(), 1..30),
    ) {
        let mut desk = Desk::new();
        let mut ended = Ended::new();
        let mut names = Vec::new();
        let mut gone = BTreeSet::new();
        for (at, turn) in turns.into_iter().enumerate() {
            let peer = at as u64 + 1;
            let free = desk.running(false) < MAX_WORKERS;
            match turn {
                Turn::Person => {
                    let request = desk.request(&format!("own-{at}"));
                    let refused = desk.order(peer, request, false, None);
                    prop_assert_eq!(refused.is_none(), free);
                    if free {
                        names.push((peer, format!("peer {peer}"), false));
                    }
                }
                Turn::Task => {
                    let key = format!("task-{at}");
                    desk.give(peer, &key);
                    names.push((peer, key, true));
                }
                Turn::Gone(index) => if let Some((peer, name, _)) = names.get(index) {
                    desk.service.on_peer_gone(*peer);
                    if !ended.contains_key(name) {
                        gone.insert(name.clone());
                    }
                },
                Turn::Advance => {
                    desk.advance(&mut ended);
                    let waits = desk.service.instances.copies.iter().any(|job| job.waiting.is_some());
                    prop_assert!(!waits || !has_room(&desk.service.instances.copies, true));
                }
            }
            prop_assert!(desk.running(false) <= MAX_WORKERS && desk.running(true) <= MAX_TASK_WORKERS);
            let tasks = desk.service.instances.copies.iter().filter(|job| job.task.is_some());
            let waits: Vec<_> = tasks.map(|job| job.waiting.is_some()).collect();
            prop_assert!(waits.is_sorted(), "{waits:?}");
        }
        desk.settle(&mut ended);
        let mut kept = Vec::new();
        for (_, name, task) in &names {
            match (ended.get(name), gone.contains(name)) {
                (Some(Ok(copy)), false) => kept.push(copy.as_ref()),
                (Some(Err(ProjectError::Cancelled)), true) => prop_assert!(task),
                (None, true) => prop_assert!(!task),
                (found, gone) => prop_assert!(false, "{name}, gone {gone}: {:?}", found.map(|r| r.as_ref().err())),
            }
        }
        prop_assert_eq!(fs::read(desk.source.join("text")).unwrap(), b"original");
        let kept_ids: BTreeSet<_> = kept.iter().map(|copy| copy.id.clone()).collect();
        until("cancelled copies go", || {
            desk.folders().iter().all(|name| name.starts_with("c-"))
        });
        prop_assert!(kept_ids.is_subset(&desk.folders()));
        let late = desk.folders().len() - kept_ids.len();
        prop_assert!(late <= gone.iter().filter(|name| name.starts_with("peer")).count());
    }
}

#[test]
fn a_lost_caller_ends_all_its_copies_at_any_step_and_leaves_the_others_alone() {
    for step in ["ordered", "copied", "saved", "published"] {
        let mut desk = Desk::new();
        desk.give(2, "other");
        for key in ["one", "two", "three"] {
            desk.give(1, key);
        }
        assert!(desk.job("three").unwrap().waiting.is_some());
        let mut ended = Ended::new();
        match step {
            "copied" => until(step, || {
                desk.folders()
                    .iter()
                    .filter(|name| name.starts_with(".preparing-"))
                    .count()
                    == 3
            }),
            "saved" | "published" => until(step, || {
                desk.advance(&mut ended);
                desk.job("one").is_none_or(|job| job.saved.is_some())
            }),
            _ => {}
        }
        if step == "published" {
            let copy = desk.job("one").and_then(|job| job.saved.clone());
            until(step, || copy.as_ref().is_none_or(|copy| at(copy).exists()));
        }
        let early = ended.contains_key("one");
        desk.service.on_peer_gone(1);
        desk.settle(&mut ended);
        assert_eq!(ended.len(), 4, "{step}");
        for key in ["one", "two", "three"] {
            let result = &ended[key];
            if let Ok(copy) = result {
                assert!(early || key != "one", "{step}: {key}");
                desk.service.remove_unstarted_copy(copy, &mut desk.log);
            } else {
                assert_eq!(result.as_ref().unwrap_err(), &ProjectError::Cancelled, "{step}: {key}");
            }
        }
        let other = ended["other"].as_ref().unwrap().clone();
        desk.holds_only(&[&other]);
        assert_eq!(files(at(&other), false), files(&desk.source, false));
        assert_eq!(fs::read(desk.source.join("text")).unwrap(), b"original");
    }
}

#[test]
fn a_copy_that_cannot_be_made_ends_alone() {
    let mut desk = Desk::new();
    git(&desk.source.clone(), &["init", "-q", "-b", "main"]);
    git(&desk.source.clone(), &["add", "-A"]);
    git(&desk.source.clone(), &["commit", "-q", "-m", "First"]);
    let mut missing = desk.request("missing");
    missing.start = CopyStart::Branch("nowhere".into());
    let mut named = desk.request("named");
    named.branch = Some("try/one".into());
    let mut same = desk.request("same");
    same.branch.clone_from(&named.branch);
    assert_eq!(desk.order(1, missing, true, None), None);
    assert_eq!(desk.order(1, named, true, None), None);
    let refused = desk.order(1, same.clone(), true, None).unwrap();
    assert_eq!(refused["message"], copies::BRANCH_TAKEN);
    desk.give(1, "plain");
    let mut ended = Ended::new();
    desk.settle(&mut ended);
    assert!(ended["missing"].is_err());
    let made = [&ended["named"], &ended["plain"]].map(|copy| copy.as_ref().unwrap().as_ref());
    desk.holds_only(&made);

    let mut again = desk.request("again");
    again.branch = Some("try/two".into());
    assert_eq!(desk.order(1, again.clone(), true, None), None);
    desk.service.on_peer_gone(1);
    again.key = "after".into();
    assert_eq!(desk.order(3, again, true, None), None);
    desk.settle(&mut ended);
    assert_eq!(said(&ended["again"]), ProjectError::Cancelled.message());
    assert_eq!(ended["after"].as_ref().unwrap().git.as_ref().unwrap().branch, "try/two");
}

#[test]
fn a_stalled_worker_loses_permission_at_the_deadline_and_cleans_up_when_it_returns() {
    for stopped in [false, true] {
        let mut desk = Desk::new();
        assert_eq!(desk.order(1, desk.request("slow"), false, None), None);
        let (send, held) = mpsc::channel();
        let steps = &mut desk.service.instances.copies[0].worker.as_mut().unwrap().steps;
        let live = std::mem::replace(steps, held);
        let step = live.recv_timeout(LIMIT).unwrap();
        let Step::Prepared(copy, _) = &step else {
            panic!("expected a request to publish");
        };
        let target = PathBuf::from(&copy.working.path);
        let staged = target.with_file_name(format!(".preparing-{}", copy.id));
        assert!(staged.is_dir() && !target.exists());
        if stopped {
            assert!(desk.service.cancel_copy(&desk.project, "slow").is_some());
        }
        desk.service.expire_pending_copies_for_test();
        assert_eq!(desk.service.next_copy_deadline(), Some(Duration::ZERO));
        let mut ended = Ended::new();
        desk.advance(&mut ended);
        let message = if stopped {
            ProjectError::Cancelled.message()
        } else {
            copies::TIMEOUT
        };
        assert_eq!(said(&ended["peer 1"]), message);
        assert_eq!(desk.service.next_copy_deadline(), None);
        assert_eq!(desk.running(false), 1);
        assert!(desk.rows().is_empty() && staged.is_dir() && !target.exists());
        send.send(step).unwrap();
        desk.advance(&mut ended);
        desk.service.instances.copies[0].worker.as_mut().unwrap().steps = live;
        desk.settle(&mut ended);
        desk.holds_only(&[]);
        assert_eq!(desk.create("slow")["reply"], "project-copy");
    }
}

#[test]
fn a_stalled_removal_of_a_failed_publication_allows_other_cancellation_replies() {
    check_stalled_removal(false);
}

#[test]
fn a_stalled_removal_of_an_unused_task_copy_allows_other_cancellation_replies() {
    check_stalled_removal(true);
}

fn failed_publication(desk: &mut Desk, task: bool, branch: Option<&str>) -> ProjectCopy {
    let mut request = desk.request("cleanup");
    request.branch = branch.map(str::to_owned);
    assert_eq!(desk.order(1, request, task, None), None);
    until("the copy is prepared", || {
        desk.folders().iter().any(|name| name.starts_with(".preparing-"))
    });
    let away = desk.dir.join("away");
    fs::rename(&desk.source, &away).unwrap();
    let mut ended = Ended::new();
    until("the copy is recorded", || {
        desk.advance(&mut ended);
        desk.job("cleanup").unwrap().saved.is_some()
    });
    let job = desk.job("cleanup").unwrap();
    until("the worker fails to publish", || {
        job.worker.as_ref().unwrap().handle.is_finished()
    });
    fs::rename(away, &desk.source).unwrap();
    *job.saved.clone().unwrap()
}

fn hold_removal(desk: &mut Desk) -> (mpsc::Receiver<std::thread::ThreadId>, mpsc::Sender<()>) {
    let (entered, syncing) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let service = std::thread::current().id();
    desk.service.instances.sync_copy_removal_for_test = Some(Box::new(move |parent| {
        let here = std::thread::current().id();
        entered.send(here).unwrap();
        if here != service {
            wait.recv_timeout(LIMIT).map_err(std::io::Error::other)?;
        }
        parent.sync_all()
    }));
    (syncing, resume)
}

fn check_stalled_removal(unused: bool) {
    let mut desk = Desk::new();
    let queued = unused.then(|| desk.made("queued"));
    let copy = if unused {
        desk.made("cleanup")
    } else {
        failed_publication(&mut desk, false, None)
    };
    let (syncing, resume) = hold_removal(&mut desk);
    if let Some(next) = queued {
        desk.ends("cleanup", Ok(copy.clone()));
        desk.ends("queued", Ok(next));
    }
    let replies = desk.service.on_wake(&mut desk.log).replies;
    assert_ne!(
        syncing.recv_timeout(LIMIT).unwrap(),
        std::thread::current().id(),
        "the service waited for the removal sync"
    );
    assert!(replies.is_empty());
    assert!(desk.service.copy_pending(&desk.project, "cleanup"));
    assert_eq!(desk.create("cleanup")["code"], "working");
    let mut wake: Vec<_> = desk
        .service
        .copy_fds()
        .map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    assert_eq!(wake.len(), 1);
    assert_eq!(crate::sys::poll(&mut wake, 0).unwrap(), 0);
    assert_eq!(desk.order(2, desk.request("other"), false, None), None);
    let worker = desk.job("other").unwrap().worker.as_ref().unwrap();
    let Step::Prepared(_, permit) = worker.steps.recv_timeout(LIMIT).unwrap() else {
        panic!("expected a request to publish");
    };
    assert!(desk.service.cancel_copy(&desk.project, "other").is_some());
    desk.service.expire_pending_copies_for_test();
    let replies = desk.service.on_wake(&mut desk.log).replies;
    let other = replies.iter().find(|reply| reply.peer_id == 2).unwrap();
    assert_eq!(other.message["code"], "cancelled");
    if !unused {
        let failed = replies.iter().find(|reply| reply.peer_id == 1).unwrap();
        assert_eq!(failed.message["message"], desk.missing_source());
    }
    assert!(desk.rows().contains_key(&copy.id));
    assert!(desk.copies().join(format!(".removing-{}", copy.id)).is_dir());
    assert!(desk.service.copy_pending(&desk.project, "cleanup"));
    assert_eq!(desk.service.copy_pending(&desk.project, "queued"), unused);
    assert_eq!(desk.service.next_copy_deadline(), None);
    assert_eq!(desk.service.next_preparing(), None);
    permit.send(Err(ProjectError::Cancelled)).unwrap();
    resume.send(()).unwrap();
    assert_eq!(crate::sys::poll(&mut wake, 20_000).unwrap(), 1);
    assert_eq!(wake[0].revents, libc::POLLIN);
    until("both keys are free", || {
        assert!(desk.service.on_wake(&mut desk.log).replies.is_empty());
        desk.service.pending_copy_keys(&desk.project).is_empty()
    });
    desk.holds_only(&[]);
    assert_eq!(desk.create("cleanup")["reply"], "project-copy");
}

#[test]
fn a_task_reports_the_publication_failure_even_if_its_removal_runs_past_the_deadline() {
    let mut desk = Desk::new();
    let copy = failed_publication(&mut desk, true, None);
    let (syncing, resume) = hold_removal(&mut desk);
    let mut ended = Ended::new();
    desk.advance(&mut ended);
    syncing.recv_timeout(LIMIT).unwrap();
    assert!(ended.is_empty());
    desk.service.expire_pending_copies_for_test();
    desk.advance(&mut ended);
    assert_eq!(said(&ended["cleanup"]), desk.missing_source());
    assert!(!desk.job("cleanup").unwrap().cancelled());
    assert!(desk.rows().contains_key(&copy.id));
    assert!(desk.service.copy_pending(&desk.project, "cleanup"));
    resume.send(()).unwrap();
    desk.settle(&mut ended);
    desk.holds_only(&[]);
}

#[test]
fn a_waiting_task_can_take_the_branch_of_a_failed_copy_after_removal() {
    for task in [true, false] {
        let mut desk = Desk::new();
        git(&desk.source, &["init", "-q", "-b", "main"]);
        git(&desk.source, &["add", "text"]);
        git(&desk.source, &["commit", "-q", "-m", "First"]);
        let mut next = desk.request("waiting");
        next.branch = Some("draft".into());
        assert!(matches!(
            desk.service.recorded().copy_plan(&next),
            Ok(CopyPlan::New { .. })
        ));
        let copy = failed_publication(&mut desk, task, next.branch.as_deref());
        let (syncing, resume) = hold_removal(&mut desk);
        let mut ended = Ended::new();
        desk.advance(&mut ended);
        syncing.recv_timeout(LIMIT).unwrap();
        let releasing = |desk: &Desk| {
            desk.service
                .releasing_copy_branch(&desk.project, "draft", Some(&copy.source))
        };
        let before = releasing(&desk);
        desk.service.expire_pending_copies_for_test();
        desk.advance(&mut ended);
        let reply = &ended[if task { "cleanup" } else { "peer 1" }];
        assert_eq!(said(reply), desk.missing_source());
        assert!(!desk.job("cleanup").unwrap().cancelled());
        assert!(matches!(
            desk.service.recorded().copy_plan(&next),
            Err(ProjectError::Invalid(reason)) if reason == copies::BRANCH_TAKEN
        ));
        assert_eq!([before, releasing(&desk)], [true, true]);
        assert!(
            !desk
                .service
                .releasing_copy_branch(&desk.project, "other", Some(&copy.source))
        );
        resume.send(()).unwrap();
        desk.settle(&mut ended);
        assert!(!releasing(&desk));
        assert_eq!(desk.order(2, next, true, None), None);
        desk.settle(&mut ended);
        let made = ended["waiting"].as_ref().unwrap();
        assert_eq!(made.git.as_ref().unwrap().branch, "draft");
        assert_eq!(git(at(made), &["branch", "--show-current"]).trim_end(), "draft");
        desk.holds_only(&[made]);
    }
}

#[test]
fn a_stalled_removal_does_not_hide_a_copy_claimed_by_a_new_or_waiting_task() {
    use crate::project::{Folder, FolderFingerprint};
    use crate::store::{Admission, BranchLimits, ChosenCopy, CopyRoot, DelegatePlan, TakenCopy};
    use crowbar_protocol::lever::{DelegateAccess, DelegateRequest, LaunchCopy};

    let mut desk = Desk::new();
    let [unused, first, second] = ["unused", "first", "second"].map(|key| desk.made(key));
    desk.sql(&format!(
        "UPDATE threads SET project_id='{}',project_state='chosen',cwd='{}' WHERE id='{PARENT}';
         INSERT INTO turns(thread_id,turn_number,message,state,created_at) VALUES ('{PARENT}',1,'Go.','working',1)",
        desk.project, first.source.path
    ));
    let (syncing, resume) = hold_removal(&mut desk);
    desk.ends("unused", Ok(unused));
    desk.service.advance_unused_copies(&mut desk.log);
    syncing.recv_timeout(LIMIT).unwrap();

    let assignment = json!({"instance":"fake","model":"example","effort":"high","brief":"Read the page."});
    let request: DelegateRequest = serde_json::from_value(json!({
        "thread":PARENT,"turn":1,"key":"work","assignments":[assignment,assignment]
    }))
    .unwrap();
    let request = DelegateGroup::from(request);
    let folder = CheckedFolder {
        cwd: first.source.path.clone(),
        identity: first.source.identity.clone(),
    };
    let admission = Admission {
        by_person: true,
        limits: BranchLimits { levels: 4, active: 12 },
        project_limit: 1,
        now: 2,
    };
    let take = |child: &str, copy: &ProjectCopy| DelegatePlan::Parent {
        child: child.into(),
        name: "Example".into(),
        mode: "ask-first".into(),
        own_mode: "ask-first".into(),
        session_id: None,
        why: None,
        copy: Some(Box::new(TakenCopy {
            alternative: None,
            copy: copy.clone(),
            folder: FolderFingerprint::checked(&[Folder {
                path: copy.working.path.clone(),
                identity: copy.working.identity.clone(),
            }]),
            read: None,
            why: None,
        })),
    };
    let later = DelegatePlan::Waits {
        access: DelegateAccess::Parent,
        mode: "ask-first".into(),
        tools: crate::store::DelegateTools::None,
        allowed: true,
        why: None,
        copy: Some(Box::new(ChosenCopy {
            options: LaunchCopy::default(),
            root: CopyRoot {
                project: second.source.clone(),
                managed: None,
            },
            why: None,
        })),
    };
    desk.prepares(1, "work", 2, vec![Slot::Made(Box::new(first.clone()), None)]);
    let plans = [take("one", &first), later];
    let started = desk
        .service
        .record()
        .begin_group(&request, &folder, &plans, admission, &mut desk.log)
        .unwrap();
    desk.service.end_prepared(&super::super::RequestKey::of(&request));
    let task = &started.receipt.tasks[1].task;
    desk.service.prepare_start(StartCopy {
        task: task.clone(),
        folder: folder.cwd,
        others_wrote: false,
        for_free_parent: false,
        slot: Slot::Made(Box::new(second.clone()), None),
    });
    let started = desk
        .service
        .record()
        .begin_waiting(task, &take("two", &second), 3, 2, &mut desk.log)
        .unwrap();
    assert!(started.is_some());
    desk.service.end_start_copies(|id| id == task);
    for (copy, child) in [(&second, "two"), (&first, "one")] {
        assert_eq!(desk.rows()[&copy.id].as_deref(), Some("\"used\""));
        let shown = desk.ask(&json!({"op":"project-copies","project":desk.project,"id":copy.id}));
        assert_eq!(shown["copies"][0]["copy"]["id"], copy.id, "{shown}");
        assert_eq!(shown["copies"][0]["used_by"]["thread"], child, "{shown}");
        assert!(!desk.service.copy_pending(&desk.project, &copy.key));
    }
    assert!(desk.service.copy_pending(&desk.project, "unused"));
    resume.send(()).unwrap();
    desk.holds_only(&[&first, &second]);
}

#[test]
fn a_failed_removal_sync_keeps_the_copy_record_and_key_until_restart() {
    let mut desk = Desk::new();
    let copy = failed_publication(&mut desk, false, None);
    desk.service.instances.sync_copy_removal_for_test = Some(Box::new(|_| Err(std::io::ErrorKind::Other.into())));
    let mut ended = Ended::new();
    desk.settle(&mut ended);
    assert_eq!(said(&ended["peer 1"]), desk.missing_source());
    let marker = desk.copies().join(format!(".removing-{}", copy.id));
    assert_eq!(files(&marker, false), files(&desk.source, false));
    assert!(desk.rows().contains_key(&copy.id));
    let retry = desk.create("cleanup");
    assert!(
        retry["message"]
            .as_str()
            .unwrap()
            .contains("files of this copy are gone"),
        "{retry}"
    );
    desk.restart();
    desk.holds_only(&[]);
    let retry = desk.create("cleanup");
    assert_eq!(retry["reply"], "project-copy");
    assert_ne!(retry["copy"]["id"], copy.id);
}

#[test]
fn what_is_not_copied_when_the_callers_time_ends_is_refused_and_the_rest_is_kept() {
    let mut desk = Desk::new();
    let soon = Instant::now() + Duration::from_millis(80);
    let (late, last) = (desk.request("late"), desk.request("last"));
    desk.give(1, "one");
    desk.give(1, "two");
    assert_eq!(desk.order(1, late, true, Some(soon)), None);
    assert_eq!(desk.order(1, last, true, Some(soon)), None);
    assert!(desk.job("last").unwrap().waiting.is_some());
    assert!(desk.service.next_copy_deadline().unwrap() <= Duration::from_millis(80));
    std::thread::sleep(soon.saturating_duration_since(Instant::now()) + Duration::from_millis(20));
    let mut ended = Ended::new();
    desk.settle(&mut ended);
    assert_eq!([said(&ended["late"]), said(&ended["last"])], [NO_TIME; 2]);
    let made = ["one", "two"].map(|key| ended[key].as_ref().unwrap().as_ref());
    desk.holds_only(&made);

    desk.give(1, "slow");
    desk.service.expire_pending_copies_for_test();
    desk.settle(&mut ended);
    assert_eq!(said(&ended["slow"]), copies::TIMEOUT);

    let far = desk.request("far");
    assert_eq!(desk.order(1, far, true, Some(Instant::now() + LIMIT)), None);
    until("the copy is saved", || {
        desk.advance(&mut ended);
        desk.job("far").is_none_or(|job| job.saved.is_some())
    });
    if desk.job("far").is_some() {
        desk.service.expire_pending_copies_for_test();
        desk.settle(&mut ended);
        assert_eq!(said(&ended["far"]), NO_TIME);
        let made = ["one", "two"].map(|key| ended[key].as_ref().unwrap().as_ref());
        desk.holds_only(&made);
    }
}

#[test]
fn a_copy_whose_source_kept_changing_says_so_when_its_time_ends_in_a_later_try() {
    let mut desk = Desk::new();
    let source = desk.source.clone();
    git(&source, &["init", "-q", "-b", "main"]);
    for n in 0..200 {
        fs::write(source.join(format!("page-{n}")), "page").unwrap();
    }
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "-m", "First"]);
    let mut made = Vec::new();
    for (key, end, expected) in [
        ("person", None, "Files in "),
        ("task", None, "Files in "),
        ("ends", Some(Instant::now() + LIMIT * 10), NO_TIME),
    ] {
        let mut in_time = 0;
        loop {
            let key = format!("{key}-{in_time}");
            let request = desk.request(&key);
            assert_eq!(desk.order(1, request, !key.starts_with("person"), end), None);
            let changed = Arc::clone(&desk.job(&key).unwrap().changed);
            let mut ended = Ended::new();
            let mut n = 0;
            until("a try ends", || {
                n += 1;
                fs::write(source.join("text"), n.to_string()).unwrap();
                desk.advance(&mut ended);
                changed.get().is_some() || !ended.is_empty()
            });
            let lock = source.join(".git/index.lock");
            fs::write(&lock, "").unwrap();
            desk.service.expire_pending_copies_for_test();
            desk.settle(&mut ended);
            fs::remove_file(&lock).unwrap();
            match ended.pop_first().unwrap().1 {
                Ok(copy) => made.push(copy),
                Err(error) if error.message().starts_with(expected) => break,
                Err(error) => assert!(error.message().starts_with("Files in "), "{key}: {error:?}"),
            }
            in_time += 1;
            assert!(in_time < 50, "every copy of {key} ended in time");
        }
        desk.holds_only(&made.iter().map(|copy| &**copy).collect::<Vec<_>>());
    }
}

#[test]
fn the_rules_of_every_folder_the_work_came_through_follow_a_copy_whatever_became_of_it() {
    let mut desk = Desk::new();
    let inner = desk.source.join("inner");
    for folder in ["inner/deep", "other", "inner-2"] {
        fs::create_dir_all(desk.source.join(folder)).unwrap();
        fs::write(desk.source.join(folder).join("page"), folder).unwrap();
    }
    let alias = desk.dir.join("alias");
    symlink(&inner, &alias).unwrap();
    let first = desk.copy_from("first", &inner.join("deep"), None);
    let second = desk.copy_from("second", &at(&first).join("other"), Some(&first));
    let third = desk.copy_from("third", at(&second), Some(&second));
    let whole = desk.copy_from("whole", &desk.source.clone(), None);
    let rules = [
        inner,
        alias,
        desk.source.clone(),
        desk.source.join("other"),
        desk.source.join("inner-2"),
    ];
    let applies = |copy: &ProjectCopy, is_shared: bool| {
        let folder = if is_shared {
            at(copy).join("other")
        } else {
            at(copy).to_owned()
        };
        let mut resolved = super::super::resolve(Some(folder.clone()), &rules, true, None);
        let checked = super::super::destination_folders(
            folder.to_str().unwrap(),
            Path::new("/"),
            &[],
            Some(&(Box::new(copy.clone()), !is_shared)),
            &rules,
            resolved.as_mut(),
        );
        checked.map(|_| resolved.unwrap().matches)
    };
    let through = [true, true, true, false, false];
    for is_shared in [false, true] {
        for copy in [&first, &second, &third] {
            assert_eq!(applies(copy, is_shared).unwrap(), through, "{} {is_shared}", copy.key);
        }
        assert_eq!(applies(&whole, is_shared).unwrap(), [false, false, true, false, false]);
    }
    fs::rename(desk.source.join("inner/deep"), desk.dir.join("deep")).unwrap();
    fs::rename(at(&first), desk.dir.join("away")).unwrap();
    for is_shared in [false, true] {
        for copy in [&second, &third] {
            assert_eq!(applies(copy, is_shared).unwrap(), through, "{} {is_shared}", copy.key);
        }
    }
    fs::rename(desk.source.join("inner"), desk.dir.join("inner")).unwrap();
    for copy in [&second, &third] {
        assert!(applies(copy, false).is_err() && applies(copy, true).is_err());
    }
    symlink(desk.source.join("other"), desk.source.join("inner")).unwrap();
    for copy in [&second, &third] {
        assert_eq!(applies(copy, false).unwrap(), [true, false, true, false, false]);
    }
}

#[test]
fn a_copy_made_for_a_delegate_takes_no_other_work_and_goes_when_no_task_takes_it() {
    let mut desk = Desk::new();
    let copy = desk.made("work");
    assert_eq!(desk.rows()[&copy.id].as_deref(), Some(r#"{"task":"t-parent"}"#));
    let listed = desk.ask(&json!({"op":"project-copies","project":desk.project}));
    assert_eq!(listed["copies"][0]["held"], true, "{listed}");
    let launch = json!({"op":"launch-thread","project":desk.project,"message":"Read it",
        "workspace":{"type":"existing_copy","id":copy.id}});
    let refused = desk.ask(&launch);
    let held = "This copy is being prepared for a delegate. Choose a different copy.";
    assert_eq!(refused["message"], held, "{refused}");
    let direct = json!({"op":"send","text":"Read it","cwd":copy.working.path});
    let refused = desk.ask(&direct);
    assert_eq!(
        refused["message"],
        "This copy is unavailable for a direct start. Return to its thread or choose another folder."
    );
    let forked = desk.service.recorded().free_copy(&copy).unwrap_err();
    assert_eq!(forked.message(), held);
    let action = json!({"id":"make","name":"Make","command":"touch made","run_on_copy_create":true});
    let edited = desk.ask(&json!({"op":"update-project","project":desk.project,"scripts":[action]}));
    let list = json!({"op":"list-projects"});
    let listed = desk.ask(&list);
    let project = &listed["projects"][0];
    assert_eq!(project["scripts"][0]["id"], "make", "{edited} {listed}");
    assert_eq!(project["copies"], json!([]));
    let run = json!({"op":"run-project-script","project":desk.project,"script_id":"make",
        "copy_path":copy.working.path,"expected_revision":project["revision"]});
    let trust = json!({"op":"update-project","project":desk.project,"expected_revision":project["revision"],
        "trusted_setup":[{"script_id":"make","command":"touch made","copy_path":copy.working.path}]});
    for request in [&run, &trust] {
        let refused = desk.ask(request);
        assert_eq!(refused["message"], held, "{refused}");
    }
    assert_eq!(files(at(&copy), false), files(&desk.source, false));
    desk.sql("UPDATE project_copies SET setup='\"used\"'");
    assert_eq!(desk.ask(&list)["projects"][0]["copies"][0]["id"], copy.id);
    let trusted = desk.ask(&trust);
    assert_eq!(trusted["reply"], "project-updated", "{trusted}");
    desk.holds_only(&[&copy]);

    let before = files(&desk.source, true);
    desk.give(1, "nobody");
    let mut waits = 0;
    until("nobody takes it", || {
        waits += desk.service.on_wake(&mut desk.log).replies.len();
        desk.service.instances.copies.is_empty()
    });
    assert_eq!(waits, 0);
    desk.holds_only(&[&copy]);
    desk.sql(&format!("DELETE FROM threads WHERE id='{PARENT}'"));
    desk.give(1, "orphan");
    let mut ended = Ended::new();
    desk.settle(&mut ended);
    assert_eq!(ended["orphan"].as_ref().unwrap_err(), &ProjectError::Cancelled);
    desk.holds_only(&[&copy]);
    assert_eq!(files(&desk.source, true), before);
}

#[test]
fn a_copy_that_may_hold_work_is_never_removed() {
    for change in ["inside", "claimed", "moved", "replaced", "used", "reserved"] {
        let mut desk = Desk::new();
        let copy = desk.made("work");
        fs::write(at(&copy).join("unique"), "keep").unwrap();
        let id = &copy.id;
        let path = &copy.working.path;
        let away = desk.dir.join("away");
        let thread = |cwd: &str| {
            format!(
                "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('t-in','opencode','OpenCode','ask-first','In','{cwd}',1,1);"
            )
        };
        match change {
            "inside" => desk.sql(&thread(&format!("{path}/pages"))),
            "claimed" => desk.sql(&format!(
                "{}UPDATE threads SET copy_id='{id}' WHERE id='t-in'",
                thread("/work/Notes")
            )),
            "moved" => desk.sql(&format!(
                "UPDATE project_copies SET details=json_set(details,'$.working.path','{}/{id}')",
                away.display()
            )),
            "replaced" => {
                fs::rename(path, &away).unwrap();
                fs::create_dir(path).unwrap();
                fs::write(at(&copy).join("unique"), "keep").unwrap();
            }
            "used" => desk.sql("UPDATE project_copies SET setup='\"used\"'"),
            _ => desk.sql(&format!(
                "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy) VALUES ('','r',zeroblob(32),'{id}')"
            )),
        }
        let given = if change == "moved" {
            desk.service.recorded().unstarted_copies().unwrap().remove(0)
        } else {
            copy.clone()
        };
        desk.service.remove_unstarted_copy(&given, &mut desk.log);
        desk.service.clear_unfinished_copies(&mut desk.log);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(fs::read(at(&copy).join("unique")).unwrap(), b"keep", "{change}");
        assert_eq!(change == "replaced", away.join("unique").exists());
        let setup = desk.rows()[id].clone();
        assert_eq!(setup.as_deref(), (change == "used").then_some("\"used\""), "{change}");
    }
}

#[test]
fn a_restart_removes_unfinished_and_unstarted_copies_and_keeps_every_other_folder() {
    let mut desk = Desk::new();
    let [published, unpublished, gone] = ["published", "unpublished", "gone"].map(|key| desk.made(key));
    let staged = |copy: &ProjectCopy| at(copy).with_file_name(format!(".preparing-{}", copy.id));
    fs::rename(at(&unpublished), staged(&unpublished)).unwrap();
    fs::remove_dir_all(at(&gone)).unwrap();
    let mut own = Vec::new();
    for key in ["own", "own-unpublished"] {
        let made = desk.create(key);
        own.push(serde_json::from_value::<ProjectCopy>(made["copy"].clone()).unwrap());
    }
    fs::rename(at(&own[1]), staged(&own[1])).unwrap();
    let outside = desk.dir.join("outside");
    let copies = desk.copies();
    for folder in [
        outside.clone(),
        copies.join(".copying-c-half/pages"),
        copies.join(".removing-c-gone/pages"),
        copies.join(".preparing-c-unknown"),
        copies.join("c-unknown"),
        copies.join("copying-c-mine"),
    ] {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("unique"), "keep").unwrap();
    }
    symlink(&outside, copies.join(".copying-c-half/link")).unwrap();
    symlink(&outside, copies.join(".copying-c-link")).unwrap();
    fs::write(copies.join(".removing-c-file"), "keep").unwrap();
    let before = files(&desk.source, true);
    desk.service.clear_unfinished_copies(&mut desk.log);
    let kept: BTreeSet<_> = [
        own[0].id.clone(),
        format!(".preparing-{}", own[1].id),
        ".preparing-c-unknown".into(),
        "c-unknown".into(),
        "copying-c-mine".into(),
        ".copying-c-link".into(),
        ".removing-c-file".into(),
    ]
    .into();
    until("the leftovers go", || desk.folders() == kept);
    assert_eq!(fs::read(outside.join("unique")).unwrap(), b"keep");
    assert_eq!(
        desk.rows().into_keys().collect::<BTreeSet<_>>(),
        own.iter().map(|copy| copy.id.clone()).collect()
    );
    assert!(!at(&published).exists());
    assert_eq!(files(&desk.source, true), before);
    desk.service.clear_unfinished_copies(&mut desk.log);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(desk.folders(), kept);
}

#[test]
fn a_failed_copy_that_was_recorded_is_never_taken_for_a_whole_one_wherever_lever_stops() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Stop {
        Recorded,
        SetAside,
        Forgotten,
        HalfRemoved,
        Never,
    }
    for repository in [false, true] {
        for stop in [
            Stop::Recorded,
            Stop::SetAside,
            Stop::Forgotten,
            Stop::HalfRemoved,
            Stop::Never,
        ] {
            let mut desk = Desk::new();
            for n in 0..20 {
                fs::write(desk.source.join(format!("page-{n}")), "page").unwrap();
            }
            if repository {
                git(&desk.source, &["init", "-q", "-b", "main"]);
                git(&desk.source, &["add", "."]);
                git(&desk.source, &["commit", "-q", "-m", "first"]);
            }
            let away = desk.dir.join("away");
            let request = desk.request("work");
            assert_eq!(desk.order(1, request, false, None), None);
            until("the copy is complete", || {
                desk.folders().iter().any(|name| name.starts_with(".preparing-"))
            });
            fs::rename(&desk.source, &away).unwrap();
            let mut ended = Ended::new();
            until("the copy is recorded", || {
                desk.advance(&mut ended);
                !desk.rows().is_empty() || !ended.is_empty()
            });
            let saved = desk.job("work").and_then(|job| job.saved.clone());
            let copy = saved.expect("a copy that is not finished");
            let worker = desk.service.instances.copies[0].worker.as_ref().unwrap();
            let failed = worker.steps.recv_timeout(LIMIT);
            assert!(matches!(failed, Ok(Step::Finished(Err(_)))), "{stop:?}");
            assert_eq!(desk.folders(), [format!(".preparing-{}", copy.id)].into());
            if stop == Stop::Never {
                desk.service
                    .discard_unpublished_copy(&copy, copies::set_aside(&copy), &mut desk.log);
                until("the folder goes", || desk.folders().is_empty());
            } else if stop != Stop::Recorded {
                let folder = copies::set_aside(&copy).unwrap().folder().unwrap();
                assert!(folder.is_some());
                let left = desk.copies().join(format!(".removing-{}", copy.id));
                assert_eq!(files(&left, false).len(), 21);
                if stop != Stop::SetAside {
                    desk.service
                        .record()
                        .forget_unpublished_copy(&copy.id, &copy.working.identity)
                        .unwrap();
                }
                if stop == Stop::HalfRemoved {
                    for n in 0..10 {
                        fs::remove_file(left.join(format!("page-{n}"))).unwrap();
                    }
                }
            }
            desk.restart();
            fs::rename(&away, &desk.source).unwrap();
            let again = desk.create("work");
            assert_eq!(again["reply"], "project-copy", "{stop:?}: {again}");
            let again: ProjectCopy = serde_json::from_value(again["copy"].clone()).unwrap();
            assert_eq!(files(at(&again), false), files(&desk.source, false), "{stop:?}");
            assert_eq!(again.id == copy.id, stop == Stop::Recorded);
            desk.holds_only(&[&again]);
        }
    }
}

#[test]
fn a_failed_copy_whose_folder_cannot_be_renamed_stays_recorded_and_whole() {
    for (task, folder) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("task {task}, blocked by a folder {folder}");
        let mut desk = Desk::new();
        let away = desk.dir.join("away");
        let request = desk.request("work");
        assert_eq!(desk.order(1, request, task, None), None);
        until("the copy is complete", || {
            desk.folders().iter().any(|name| name.starts_with(".preparing-"))
        });
        let staged = desk.folders().pop_first().unwrap();
        let id = staged.strip_prefix(".preparing-").unwrap().to_owned();
        let blocker = desk.copies().join(format!(".removing-{id}"));
        if folder {
            fs::create_dir(&blocker).unwrap();
        } else {
            fs::write(&blocker, "keep").unwrap();
        }
        fs::rename(&desk.source, &away).unwrap();
        let mut ended = Ended::new();
        desk.settle(&mut ended);
        let reply = &ended[if task { "work" } else { "peer 1" }];
        assert_eq!(said(reply), desk.missing_source(), "{what}");
        fs::rename(&away, &desk.source).unwrap();
        let held = task.then_some(r#"{"task":"t-parent"}"#);
        assert_eq!(desk.rows()[&id].as_deref(), held, "{what}");
        let whole = files(&desk.source, false);
        assert_eq!(files(&desk.copies().join(&staged), false), whole, "{what}");
        desk.restart();
        if folder {
            until("the empty folder goes", || !blocker.exists());
        }
        if task && !desk.rows().contains_key(&id) {
            until("the copy goes", || desk.folders().is_empty());
            continue;
        }
        assert_eq!(desk.rows()[&id], None, "{what}");
        let again = desk.create("work");
        assert_eq!(again["copy"]["id"], id, "{what}: {again}");
        assert_eq!(files(&desk.copies().join(&id), false), whole, "{what}");
        assert_eq!(blocker.exists(), !folder);
    }
}

#[test]
fn a_failed_copy_whose_folder_is_gone_or_replaced_is_forgotten() {
    for replaced in [false, true] {
        let mut desk = Desk::new();
        let copy = desk.made("work");
        let staged = at(&copy).with_file_name(format!(".preparing-{}", copy.id));
        fs::rename(at(&copy), desk.dir.join("away")).unwrap();
        if replaced {
            fs::create_dir(&staged).unwrap();
            fs::write(staged.join("unique"), "keep").unwrap();
        }
        desk.service
            .discard_unpublished_copy(&copy, copies::set_aside(&copy), &mut desk.log);
        assert!(desk.rows().is_empty());
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(staged.join("unique").exists(), replaced);
    }
}

#[test]
fn listed_projects_show_a_whole_page_of_copies_whatever_delegates_are_given() {
    let mut desk = Desk::new();
    let mut own = Vec::new();
    let mut held = Vec::new();
    for n in 0..18 {
        if [2, 3].contains(&n) {
            held.push(desk.made(&format!("task-{n}")));
        }
        let made = desk.create(&format!("own-{n}"));
        own.push(made["copy"]["id"].clone());
    }
    held.push(desk.made("task-last"));
    own.reverse();
    let shown = |copies: &Value| -> Vec<Value> {
        let copies = copies.as_array().unwrap().iter();
        copies.map(|copy| copy["id"].clone()).collect()
    };
    let project = desk.ask(&json!({"op":"list-projects"}))["projects"][0].clone();
    assert_eq!(shown(&project["copies"]), own[..16]);
    assert_eq!(project["copies_before"], own[15]);
    for copy in &held {
        desk.service.remove_unstarted_copy(copy, &mut desk.log);
    }
    let rest = desk.ask(&json!({"op":"project-copies","project":desk.project,"before":project["copies_before"]}));
    let rest: Vec<_> = rest["copies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["copy"]["id"].clone())
        .collect();
    assert_eq!(rest, own[16..]);
}

fn group(key: &str) -> DelegateGroup {
    DelegateGroup {
        team: None,
        team_offer: None,
        roles: Vec::new(),
        goal: None,
        inherited_goal: false,
        allow_unreviewed: None,
        fleet: None,
        thread: PARENT.into(),
        turn: 1,
        key: key.into(),
        purpose: None,
        messages: false,
        earlier_turns: false,
        alternatives: false,
        history: None,
        report: crowbar_protocol::lever::TaskReport::Each,
        assignments: Vec::new(),
        replaces: Vec::new(),
        replacements: Default::default(),
        retries: Default::default(),
        unapproved: Default::default(),
        reassigned_limits: Default::default(),
        message_choice: None,
        evidence: None,
        reviewed_target: None,
    }
}

fn checking(key: &str) -> AssignmentCheck {
    AssignmentCheck {
        incoming: None,
        caller: None,
        request: Box::new(group(key)),
        proposed: Vec::new(),
        reviewed: None,
        allowed: true,
        folders: FolderRules {
            cwd: "/work/Notes".into(),
            revision: 0,
            rules: Vec::new(),
        },
        targets: None,
        copies: Vec::new(),
        prepared: false,
    }
}

impl Desk {
    fn prepares(&mut self, peer: u64, key: &str, places: usize, slots: Vec<Slot>) {
        self.prepares_for(PARENT, peer, key, places, slots);
    }

    fn prepares_for(&mut self, parent: &str, peer: u64, key: &str, places: usize, slots: Vec<Slot>) {
        let mut check = checking(key);
        check.request.thread = parent.into();
        let digest = check.request.digest().unwrap();
        let slots = slots.into_iter().enumerate().collect();
        self.service
            .prepare(Preparing::new(peer, check, digest, (places, Vec::new()), slots));
    }

    fn ends(&mut self, key: &str, result: Result<ProjectCopy, ProjectError>) {
        let result = result.map(|copy| Slot::Made(Box::new(copy), None));
        self.service.task_copy_ended(key, result, &mut self.log);
    }

    fn told(&mut self) -> Vec<(u64, String)> {
        let replies = self.service.drain_peer_replies().into_iter();
        replies
            .map(|reply| (reply.peer_id, reply.message.refusal_message().unwrap().to_owned()))
            .collect()
    }
}

fn ordered(key: &str) -> Slot {
    Slot::Ordered(key.into())
}

const STOPPED: &str = "The work was stopped before it began. No task was given and the project was left as it is.";

#[test]
fn a_late_copy_of_an_ended_request_never_goes_to_the_next_one_with_the_same_key() {
    let mut desk = Desk::new();
    let (late, next) = (desk.made("late"), desk.made("next"));
    desk.prepares(1, "work", 1, vec![ordered("first try")]);
    desk.service.instances.on_peer_gone(1);
    assert_eq!(desk.service.next_preparing(), Some(Duration::ZERO));
    assert!(!desk.service.is_preparing(&group("work")));
    desk.prepares(2, "work", 1, vec![ordered("second try")]);
    desk.service.advance_preparing(&mut desk.log);
    desk.ends("first try", Ok(late));
    desk.ends("second try", Ok(next.clone()));
    let slot = desk.service.slot(&group("work"), 0);
    assert!(matches!(slot, Some(Slot::Made(copy, _)) if copy.id == next.id));
    desk.holds_only(&[&next]);
    assert_eq!(desk.told(), []);
    desk.service.cancel_checks(Some(PARENT), Some(1));
    assert_eq!(desk.told(), [(2, STOPPED.into())]);
    let late = AssignmentCheck {
        prepared: true,
        ..checking("work")
    };
    let result = ProjectResult::default();
    let answer = desk.service.checked_assignment(2, late, &result, &mut desk.log);
    assert!(answer.is_none(), "a check that ends after its request answers nothing");
    assert_eq!(desk.service.next_preparing(), Some(Duration::ZERO));
    desk.service.advance_preparing(&mut desk.log);
    assert_eq!(desk.service.next_preparing(), None);
    desk.holds_only(&[]);
}

#[test]
fn retention_waits_for_the_returning_teammate_through_each_assignment_check() {
    use crate::service::decode::SendRequest;
    use crate::service::instances::DirectoryRequest;
    use crate::service::{SendCaller, SendClient};
    use crowbar_protocol::lever::{ClientRequest, ReviewCopies};

    let mut desk = desk_in_copy();
    let id = desk.rows().into_keys().next().unwrap();
    let other = desk.create("other")["copy"]["id"].as_str().unwrap().to_owned();
    let [selected, unrelated] = [id, other].map(|id| {
        let target = ReviewCopies::Copy {
            project: desk.project.clone(),
            id,
        };
        desk.service.recorded().removal_plan(target, None).unwrap()
    });
    assert!(desk.service.retention_inputs(&selected).is_some());
    let target = json!({"instance":"fake","model":"fixture","effort":"high"});
    let message = json!({"op":"send","thread":"t-source","text":"Revise the book",
    "delegate":{"kind":"saved","choice":{"members":[
        {"role":"implementer","target":target,"access":"parent"},
        {"role":"tester","target":target,"access":"parent","continue_child":PARENT}
    ]}}});
    let pending = || {
        let mut check = checking("again");
        check.request.thread = "t-source".into();
        check.request.assignments = serde_json::from_value(json!([
            {"instance":"fake","model":"fixture","effort":"high","role":"implementer",
                "brief":"Revise the book","workspace":{"type":"copy"}},
            {"instance":"fake","model":"fixture","effort":"high","role":"tester",
                "brief":"Check the book","continue_child":PARENT}
        ]))
        .unwrap();
        check.copies.push(selected.review.copies[0].copy.clone());
        check
    };
    let client = SendClient {
        peer_id: 1,
        caller: SendCaller::Person,
        from_surface: false,
    };
    let request = serde_json::from_value(message).unwrap();
    let ClientRequest::Send { delegate, .. } = &request else {
        panic!("a message");
    };
    let mut waiting = SendRequest::to_thread("t-source", "Revise the book").ok().unwrap();
    waiting.delegate.clone_from(delegate);
    let send = ProjectCheck::SendDelegate {
        client,
        request: Box::new(request),
        folders: desk.service.folder_rules("/work/Notes".into()),
        models_read: false,
    };
    let destination = ProjectCheck::Destination {
        client,
        request: Box::new(DirectoryRequest::Send(Box::new(waiting.clone()))),
        cwd: "/work/Notes".into(),
        reserved: Vec::new(),
    };
    let roles = ProjectCheck::ReadRoles {
        request: pending().request,
        reads: Vec::new(),
        bridge: None,
    };
    let held = |desk: &Desk, stage: &str| {
        assert!(
            desk.service.retention_inputs(&selected).is_none(),
            "the copy was eligible during {stage}"
        );
        assert!(
            desk.service.retention_inputs(&unrelated).is_some(),
            "the unrelated copy was held during {stage}"
        );
    };
    let checking_project = |peer, check| PendingProject {
        activity_id: Default::default(),
        publication: None,
        moving: None,
        evidence: false,
        request: Some((peer, check)),
        deadline: Instant::now() + LIMIT,
        wake: UnixStream::pair().unwrap().0,
        result: mpsc::channel().1,
    };
    for (stage, check) in [
        ("message", send),
        ("folder", destination),
        ("roles", roles),
        ("assignment", ProjectCheck::Assign(pending())),
    ] {
        desk.service.instances.projects.push(checking_project(Some(1), check));
        held(&desk, stage);
        desk.service.instances.on_peer_gone(1);
        assert!(desk.service.retention_inputs(&selected).is_some());
    }
    let mut visual = waiting.clone();
    visual.shares = serde_json::from_value(json!([{"kind":"window","scope":"once","target":"viewer"}])).unwrap();
    desk.service.hold_captured_send(
        8,
        Box::new(crate::service::ops::CapturedSend {
            client: SendClient {
                from_surface: true,
                ..client
            },
            thread_id: "t-source".into(),
            request: visual,
            attached: Default::default(),
            refused: None,
        }),
    );
    let during_capture = desk.service.retention_inputs(&selected).is_none();
    assert!(desk.service.retention_inputs(&unrelated).is_some());
    let captured = desk
        .service
        .take_captured_send(8, &mut wire::Effects::default())
        .unwrap();
    desk.service.hold_captured_send(8, Box::new(captured));
    let folder = ProjectCheck::Capture {
        id: 8,
        thread: Some("t-source".into()),
        copy: None,
        cwd: "/work/Notes".into(),
        reserved: Vec::new(),
    };
    desk.service.instances.projects.push(checking_project(None, folder));
    let during_recheck = desk.service.retention_inputs(&selected).is_none();
    assert!(desk.service.retention_inputs(&unrelated).is_some());
    desk.service.on_peer_gone(1);
    assert!(desk.service.retention_inputs(&selected).is_some());
    desk.service.instances.projects.pop().unwrap();
    assert_eq!(
        [during_capture, during_recheck],
        [true, true],
        "protect the teammate through capture and folder recheck"
    );
    desk.service.discovery.hold_send(client, "t-source", waiting);
    held(&desk, "history");
    desk.service.discovery.mark_pending_sends_stopped("t-source");
    assert!(desk.service.retention_inputs(&selected).is_some());
    let work = pending();
    let digest = work.request.digest().unwrap();
    let slots = [(0, ordered("another copy"))].into_iter().collect();
    desk.service
        .prepare(Preparing::new(1, work, digest, (2, Vec::new()), slots));
    held(&desk, "preparing");
    desk.service.instances.on_peer_gone(1);
    assert!(desk.service.retention_inputs(&selected).is_some());
}

#[test]
fn a_pending_retry_only_holds_the_failed_member_it_uses() {
    let mut desk = Desk::new();
    let mut pending = checking("work");
    pending.request.retries.insert(0, "reviewer-task".into());
    let digest = pending.request.digest().unwrap();
    let slots = [(0, ordered("one"))].into_iter().collect();
    desk.service
        .prepare(Preparing::new(1, pending, digest, (1, Vec::new()), slots));
    let held =
        |desk: &Desk, request: &DelegateGroup| desk.service.pending_choices_for(request).cloned().collect::<Vec<_>>();
    let mut separate = group("another");
    assert_eq!(held(&desk, &separate), ["reviewer-task"]);
    separate.thread = "other".into();
    assert!(held(&desk, &separate).is_empty());
    separate.thread = PARENT.into();
    separate.key = "work".into();
    assert!(held(&desk, &separate).is_empty());
    separate.turn += 1;
    assert_eq!(held(&desk, &separate), ["reviewer-task"]);
    desk.service.instances.on_peer_gone(1);
    assert!(held(&desk, &separate).is_empty());
}

#[test]
fn a_checked_replacement_holds_its_choice_until_the_service_takes_the_result() {
    let mut desk = Desk::new();
    let mut pending = checking("replacement");
    pending.request.replaces.push("reader-task".into());
    let (send, result) = mpsc::channel();
    desk.service.instances.projects.push(PendingProject {
        activity_id: Default::default(),
        publication: None,
        moving: None,
        evidence: false,
        request: Some((Some(1), ProjectCheck::Assign(pending))),
        deadline: Instant::now() + LIMIT,
        wake: UnixStream::pair().unwrap().0,
        result,
    });
    let request = group("retry");
    let held = |desk: &Desk| desk.service.pending_choices_for(&request).any(|id| id == "reader-task");
    assert!(held(&desk));
    send.send(ProjectResult::default()).unwrap();
    desk.service.collect_project_results();
    assert!(held(&desk));
    assert!(desk.service.has_pending_assign(PARENT, 1, "retry"));
    assert!(matches!(
        desk.service.next_project_result(),
        Some((Some(1), ProjectCheck::Assign(_), _))
    ));
    assert!(!held(&desk));
    assert!(!desk.service.has_pending_assign(PARENT, 1, "retry"));
}

#[test]
fn a_request_whose_caller_is_gone_is_no_other_work_of_the_turn() {
    let mut desk = Desk::new();
    desk.prepares(1, "work", 1, vec![ordered("one")]);
    assert!(desk.service.has_pending_assign(PARENT, 1, "again"));
    assert!(!desk.service.has_pending_assign(PARENT, 1, "work"));
    desk.service.instances.on_peer_gone(1);
    assert!(!desk.service.has_pending_assign(PARENT, 1, "again"));
}

#[test]
fn a_check_of_a_copy_that_a_waiting_task_no_longer_has_starts_nothing_and_leaves_its_new_copy() {
    let mut desk = Desk::new();
    let (old, new) = (desk.made("old"), desk.made("new"));
    desk.service.prepare_start(StartCopy {
        task: "task-1".into(),
        folder: "/work/Notes".into(),
        others_wrote: false,
        for_free_parent: false,
        slot: ordered("second try"),
    });
    desk.ends("second try", Ok(new.clone()));
    let late = StartCheck {
        policy_only: false,
        task: "task-1".into(),
        parent: PARENT.into(),
        folders: desk.service.folder_rules("/work/Notes".into()),
        targets: None,
        copy: Some(Box::new(old.clone())),
    };
    let result = ProjectResult::default();
    assert!(desk.service.checked_task_start(late, &result, &mut desk.log).is_empty());
    let kept = desk.service.start_copy_of("task-1").and_then(StartCopy::made);
    assert_eq!(kept, Some(&new));
    desk.ends("first try", Ok(old));
    desk.holds_only(&[&new]);
    desk.service.end_start_copies(|task| task == "task-1");
    assert_eq!(desk.service.next_preparing(), Some(Duration::ZERO));
    desk.service.advance_preparing(&mut desk.log);
    desk.holds_only(&[]);
}

#[test]
fn copies_that_were_ordered_and_not_begun_end_with_their_request_without_waiting_for_an_event() {
    let mut desk = Desk::new();
    let keys = ["one", "two", "three", "four"];
    for key in keys {
        desk.give(1, key);
    }
    desk.prepares(1, "work", 4, keys.map(ordered).into());
    assert!(desk.job("four").unwrap().worker.is_none());
    assert_ne!(desk.service.next_copy_deadline(), Some(Duration::ZERO));
    desk.service.cancel_checks(Some(PARENT), None);
    assert_eq!(desk.service.next_copy_deadline(), Some(Duration::ZERO));
    let mut ended = Ended::new();
    desk.settle(&mut ended);
    assert!(keys.iter().all(|key| ended[*key] == Err(ProjectError::Cancelled)));
    desk.holds_only(&[]);
}

#[test]
fn work_the_person_gave_ends_when_its_parent_is_archived_deleted_or_stopping() {
    for (how, sql) in [
        ("archived", "UPDATE threads SET archived=1"),
        ("gone", "DELETE FROM threads"),
        ("stopping", ""),
    ] {
        let mut desk = Desk::new();
        let copy = desk.made("one");
        desk.prepares(
            1,
            "work",
            2,
            vec![Slot::Made(Box::new(copy.clone()), None), ordered("two")],
        );
        desk.service.advance_preparing(&mut desk.log);
        desk.holds_only(&[&copy]);
        assert_eq!(desk.told(), [], "{how}");
        if sql.is_empty() {
            desk.service.cancel_checks(None, None);
        } else {
            desk.sql(sql);
        }
        desk.service.advance_preparing(&mut desk.log);
        assert_eq!(desk.told(), [(1, STOPPED.into())], "{how}");
        desk.holds_only(&[]);
    }
}

#[test]
fn a_settled_request_waits_for_a_free_folder_check_without_waiting_for_an_event() {
    let mut desk = Desk::new();
    let copy = desk.made("one");
    desk.prepares(1, "work", 1, vec![ordered("one")]);
    assert_eq!(desk.service.next_preparing(), None);
    let mut results = Vec::new();
    for peer in 10..18 {
        let (tx, result) = mpsc::channel::<ProjectResult>();
        results.push(tx);
        desk.service.instances.projects.push(PendingProject {
            activity_id: Default::default(),
            publication: None,
            moving: None,
            evidence: false,
            request: Some((
                Some(peer),
                ProjectCheck::Save {
                    revision: 0,
                    expected: Vec::new(),
                    projects: Vec::new(),
                },
            )),
            deadline: Instant::now() + LIMIT,
            wake: UnixStream::pair().unwrap().0,
            result,
        });
    }
    desk.ends("one", Ok(copy));
    desk.service.advance_preparing(&mut desk.log);
    assert_eq!(desk.service.instances.projects.len(), 8);
    assert_eq!(
        desk.service.next_preparing(),
        Some(crate::service::journal::UNSAVED_RETRY)
    );
    results.clear();
    assert_eq!(desk.service.checked_projects().len(), 8);
    desk.service.advance_preparing(&mut desk.log);
    assert_eq!(desk.service.next_preparing(), None);
    let [
        PendingProject {
            request: Some((Some(1), ProjectCheck::Assign(check))),
            ..
        },
    ] = desk.service.instances.projects.as_slice()
    else {
        panic!("one check of the copies");
    };
    assert!(check.prepared && check.copies.len() == 1);
}

#[test]
fn places_held_for_copies_count_against_the_parent_and_the_branch_but_not_against_themselves() {
    let mut desk = Desk::new();
    let taken = |desk: &Desk, thread: &str, except: Option<&DelegateGroup>| {
        let taken = desk.service.places_taken(thread, None, except).unwrap().unwrap();
        (taken.parent, taken.branch)
    };
    desk.sql(
        "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('t-child','opencode','OpenCode','ask-first','Child','/work/Notes',1,1),
         ('t-other','opencode','OpenCode','ask-first','Other','/work/Notes',1,1);
         INSERT INTO turns(thread_id,turn_number,message,state,created_at)
         VALUES ('t-parent',1,'Go.','working',1),('t-child',1,'Go.','working',1);
         INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at,report)
         VALUES ('g-1','folder','t-parent',1,'given','','collecting',1,'each');
         INSERT INTO tasks(id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,state,created_at,child_thread,child_turn,limited_to)
         VALUES ('task-1','high',0,1,0,'g-1',0,'fake','m','/work/Notes','full-access','working',1,'t-child',1,'parent')",
    );
    assert_eq!(taken(&desk, PARENT, None), (1, 1));
    desk.prepares(1, "work", 2, vec![ordered("one"), ordered("two")]);
    assert_eq!(taken(&desk, PARENT, None), (3, 3));
    assert_eq!(taken(&desk, "t-child", None), (0, 3));
    assert_eq!(taken(&desk, "t-other", None), (0, 0));
    assert_eq!(taken(&desk, PARENT, Some(&group("work"))), (1, 1));
    assert_eq!(taken(&desk, PARENT, Some(&group("another"))), (3, 3));
    desk.ends("one", Err(ProjectError::Cancelled));
    assert_eq!(taken(&desk, PARENT, None), (3, 3));
    desk.service.cancel_checks(Some(PARENT), None);
    assert_eq!(taken(&desk, PARENT, None), (1, 1));
}

#[test]
fn an_agents_copies_leave_time_for_the_check_after_them_and_each_account_it_verifies() {
    let mut desk = Desk::new();
    let account =
        json!({"op":"add-instance","instance":{"id":"codex","name":"Codex","kind":"codex","program":"/bin/true"}});
    assert_eq!(desk.ask(&account)["reply"], "instance");
    let mut check = checking("work");
    assert_eq!(desk.service.time_for_copies(&check), None);
    let arrived = Instant::now();
    check.caller = Some(Box::new(MainCaller {
        proof: MainProof::Queued(desk.person),
        turn: 1,
        auth: String::new(),
        token: String::new(),
        session: String::new(),
        arrived,
    }));
    let folder = CheckedFolder {
        cwd: "/work/Notes".into(),
        identity: String::new(),
    };
    for (instances, seconds) in [(vec![], 200), (vec!["fake"], 200), (vec!["fake", "codex"], 190)] {
        let instances: BTreeSet<_> = instances.into_iter().map(str::to_owned).collect();
        check.targets = Some((folder.clone(), instances));
        assert_eq!(
            desk.service.time_for_copies(&check),
            Some(arrived + Duration::from_secs(seconds))
        );
    }
}

fn interrupt_action_recovery(desk: &Desk) {
    desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key GLOB 'process_group:a-*'");
}

#[test]
fn copy_review_keeps_the_copy_of_an_interrupted_action_without_signal_authority() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_action(desk_in_copy(), false);
    let root = desk.dir.join("groups");
    interrupt_action_recovery(&desk);
    recover_actions(&mut desk, None);
    let id = desk.rows().into_keys().next().unwrap();
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let first = desk.ask(&request);
    recover_actions(&mut desk, Some(root.clone()));
    let second = desk.ask(&request);
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    finish_action(&group, child);
    let third = desk.ask(&request);
    recover_actions(&mut desk, Some(root));
    assert!(
        desk.service
            .store
            .saved_groups()
            .unwrap()
            .keys()
            .all(|id| !id.starts_with("a-"))
    );
    for review in [&first, &second] {
        assert_eq!(review["code"], "refused", "{first} {second}");
        assert!(review["message"].as_str().unwrap().contains("command"));
    }
    assert_eq!(third["reply"], "copy-review", "{third}");
}

#[test]
fn copy_retention_keeps_the_copy_after_interrupted_recovery_without_signalling_a_replacement() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_action(expired_copy(), false);
    let root = desk.dir.join("groups");
    interrupt_action_recovery(&desk);
    let old = group.with_file_name("old");
    fs::rename(&group, &old).unwrap();
    fs::create_dir(&group).unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    recover_actions(&mut desk, Some(root));
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    desk.service.release_drained_copies();
    let id = desk.rows().into_keys().next().unwrap();
    assert!(desk.service.cgroups.action_uses_copy(&desk.project, &id));
    fs::rename(&group, group.with_file_name("replacement")).unwrap();
    fs::rename(&old, &group).unwrap();
    check_retention_while_busy(desk, child, |child| finish_action(&group, child));
}

#[test]
fn machine_activity_preview_agrees_with_stop_when_a_known_worker_cannot_be_sampled() {
    use rustix::process::{Resource, getrlimit, setrlimit};
    use std::os::fd::AsRawFd;

    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), true);
    let request = json!({"op":"inspect-activity","request":1,"query":{"action":"preview","thread":PARENT}});
    let before = desk.ask(&request);
    let saved = getrlimit(Resource::Nofile);
    let mut limited = saved;
    let spare = fs::File::open(&group).unwrap();
    limited.current = Some(u64::try_from(spare.as_raw_fd()).unwrap() + 1);
    setrlimit(Resource::Nofile, limited).unwrap();
    drop(spare);
    let preview = desk.ask(&request);
    let direct = desk.service.stop_process_group(PARENT);
    let protects_copy = desk.service.processes_using_copy(PARENT);
    setrlimit(Resource::Nofile, saved).unwrap();
    let after = desk.ask(&request);
    finish_command(&group, child);
    assert_eq!(before["report"]["targets"][0]["background_processes"], 1, "{before}");
    assert_eq!(after["report"]["targets"][0]["background_processes"], 1, "{after}");
    assert!(direct && protects_copy, "{direct} {protects_copy} {preview}");
    assert_eq!(
        preview["report"]["view"], "preview",
        "direct={direct} copy={protects_copy} {preview}"
    );
    assert!(
        preview["report"]["targets"][0]["background_processes"].is_null(),
        "{preview}"
    );
}

#[test]
fn machine_activity_distinguishes_earlier_jobs_from_a_draining_project_action() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, mut child) = recovered_command(desk_in_copy(), true);
    let action = group.join("project-action");
    let job = group.join("job");
    fs::create_dir(&action).unwrap();
    let mut sibling = crate::sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    fs::write(action.join("cgroup.procs"), sibling.id().to_string()).unwrap();
    fs::write(action.join("cgroup.events"), "populated 1\n").unwrap();
    let request = json!({"op":"inspect-activity","request":1,"query":{"action":"preview","thread":PARENT}});
    let before = desk.ask(&request);
    fs::write(job.join("cgroup.events"), "populated 1\n").unwrap();
    fs::remove_file(job.join("cgroup.procs")).unwrap();
    let beside = desk.ask(&request);
    let selected = desk.service.stop_process_group(PARENT);
    let protects_copy = desk.service.processes_using_copy(PARENT);
    let kill = group.join("cgroup.kill");
    fs::write(&kill, "").unwrap();
    let all = desk.ask(&json!({"op":"stop-all"}));
    let delivered = fs::read_to_string(&kill).unwrap();
    child.wait().unwrap();
    fs::write(job.join("cgroup.events"), "populated 0\n").unwrap();
    let alone = desk.ask(&request);
    let action_only = desk.service.stop_process_group(PARENT);
    sibling.wait().unwrap();
    assert_eq!(before["report"]["targets"][0]["background_processes"], 1, "{before}");
    assert_eq!(all["stopped"], json!([PARENT]), "{all}");
    assert_eq!(delivered, "1\n");
    assert!(!action_only, "{alone}");
    assert!(protects_copy);
    assert_eq!(
        beside["report"]["view"], "preview",
        "direct={selected} copy={protects_copy} {beside} {alone}"
    );
    assert!(selected);
    assert!(
        beside["report"]["targets"][0]["background_processes"].is_null(),
        "{beside}"
    );
}

#[test]
fn machine_activity_reports_an_unknown_count_when_only_some_earlier_workers_are_visible() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = recovered_command(desk_in_copy(), true);
    let job = group.join("other");
    fs::create_dir(&job).unwrap();
    fs::write(job.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(job.join("cgroup.procs"), "").unwrap();
    let request = json!({"op":"inspect-activity","request":1,"query":{"action":"preview","thread":PARENT}});
    let partial = desk.ask(&request);
    fs::write(job.join("cgroup.events"), "populated 0\n").unwrap();
    let complete = desk.ask(&request);
    finish_command(&group, child);
    assert_eq!(partial["report"]["view"], "preview", "{partial}");
    assert!(
        partial["report"]["targets"][0]["background_processes"].is_null(),
        "{partial}"
    );
    assert_eq!(
        complete["report"]["targets"][0]["background_processes"], 1,
        "{complete}"
    );
}

#[test]
fn copy_review_waits_for_an_action_that_selected_another_folder() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    for restart in [false, true] {
        let (desk, group, child) = draining_copy_action(desk_in_copy(), restart, Some("t-original"));
        check_review_while_busy(desk, |_| finish_action(&group, child));
    }
}

#[test]
fn copy_retention_waits_for_an_action_that_selected_another_folder() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    for restart in [true, false] {
        let (desk, group, child) = draining_copy_action(expired_copy(), restart, Some("t-original"));
        check_retention_while_busy(desk, child, |child| finish_action(&group, child));
    }
}

#[test]
fn copy_review_retains_a_nested_destination_if_recovery_was_interrupted() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, Some("t-original"));
    let root = desk.dir.join("groups");
    desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:t-original'");
    recover_actions(&mut desk, None);
    let id = desk.rows().into_keys().next().unwrap();
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let first = desk.ask(&request);
    recover_actions(&mut desk, Some(root));
    let second = desk.ask(&request);
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    finish_action(&group, child);
    let third = desk.ask(&request);
    for review in [&first, &second] {
        assert_eq!(review["code"], "refused", "{first} {second}");
        assert!(review["message"].as_str().unwrap().contains("command"));
    }
    assert_eq!(third["reply"], "copy-review", "{third}");
}

#[test]
fn copy_review_waits_only_for_the_action_after_deleting_its_thread() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, Some(ORIGINAL));
    let root = desk.dir.join("groups");
    desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:t-original'");
    recover_actions(&mut desk, Some(root));
    let reply = desk.ask(&json!({"op":"delete","thread":ORIGINAL}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    check_review_while_busy(desk, |_| finish_action(&group, child));
}

#[test]
fn copy_review_does_not_revive_a_nested_reservation_after_confirming_vacancy() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    for interrupted in [false, true] {
        let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, Some("t-original"));
        let root = desk.dir.join("groups");
        if interrupted {
            desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:t-original'");
        }
        finish_action(&group, child);
        let id = desk.rows().into_keys().next().unwrap();
        let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
        recover_actions(&mut desk, Some(root));
        let verified = desk.ask(&request);
        assert_eq!(verified["reply"], "copy-review", "{verified}");
        recover_actions(&mut desk, None);
        let later = desk.ask(&request);
        assert_eq!(later["reply"], "copy-review", "{interrupted} {later}");
    }
}

#[test]
fn copy_review_comparing_first_releases_a_drained_copy_across_restart() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    for owner in [None, Some("t-original")] {
        let (mut desk, group, child) = draining_copy_action(desk_in_copy(), true, owner);
        let id = desk.rows().into_keys().next().unwrap();
        let compare = json!({"op":"integrate-copies","project":desk.project,"action":{"type":"compare","copies":[id]}});
        let busy = desk.ask(&compare);
        finish_action(&group, child);
        assert_eq!(busy["code"], "refused", "{busy}");
        let first = desk.ask(&compare);
        assert!(first["changes"].is_array(), "{first}");
        recover_actions(&mut desk, None);
        let again = desk.ask(&compare);
        assert_eq!(again["changes"], first["changes"], "{owner:?} {again}");
    }
}

#[test]
fn copy_review_remembers_vacancy_when_the_action_drains_after_recovery() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let mut revived = Vec::new();
    for (thread, interrupted) in [
        (Some("t-original"), false),
        (Some("t-original"), true),
        (None, false),
        (None, true),
    ] {
        let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, thread);
        let root = desk.dir.join("groups");
        if interrupted {
            desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key GLOB 'process_group:*'");
        }
        recover_actions(&mut desk, Some(root));
        let id = desk.rows().into_keys().next().unwrap();
        let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
        let busy = desk.ask(&request);
        finish_action(&group, child);
        assert_eq!(busy["code"], "refused", "{busy}");
        assert!(busy["message"].as_str().unwrap().contains("command"), "{busy}");
        let verified = desk.ask(&request);
        assert_eq!(verified["reply"], "copy-review", "{verified}");
        recover_actions(&mut desk, None);
        let later = desk.ask(&request);
        if later["reply"] != "copy-review" {
            revived.push((thread, interrupted, later));
        }
    }
    assert!(revived.is_empty(), "revived saved reservations: {revived:?}");
}

#[test]
fn copy_review_follows_the_action_that_was_still_running_at_recovery() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    for interrupted in [false, true] {
        let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, Some("t-original"));
        if interrupted {
            desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:t-original'");
        }
        let root = desk.dir.join("groups");
        recover_actions(&mut desk, Some(root));
        let original = group.with_file_name("draining");
        fs::rename(&group, &original).unwrap();
        fs::create_dir(&group).unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        check_review_while_busy(desk, |_| {
            assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
            finish_action(&original, child);
        });
    }
}

#[test]
fn copy_review_follows_an_interrupted_action_when_its_entire_owner_moves() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, Some("t-original"));
    desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:t-original'");
    let root = desk.dir.join("groups");
    recover_actions(&mut desk, Some(root));
    let original = desk.dir.join("draining");
    fs::rename(group.parent().unwrap(), &original).unwrap();
    desk.service.release_drained_copies();
    let id = desk.rows().into_keys().next().unwrap();
    assert!(desk.service.cgroups.action_uses_copy(&desk.project, &id));
    check_review_while_busy(desk, |_| finish_action(&original.join("project-action"), child));
}

#[test]
fn copy_review_follows_a_standalone_action_after_its_recovered_group_moves() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (desk, group, child) = draining_action(desk_in_copy(), true);
    let original = group.with_file_name("draining");
    fs::rename(&group, &original).unwrap();
    check_review_while_busy(desk, |_| finish_action(&original, child));
}

#[test]
fn copy_review_does_not_revive_a_standalone_reservation_after_a_later_action() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_action(desk_in_copy(), false);
    let id = desk.rows().into_keys().next().unwrap();
    finish_action(&group, child);
    let source = desk
        .service
        .recorded()
        .managed_copy(&desk.project, &id)
        .unwrap()
        .source
        .clone();
    let command = serde_json::from_value(json!({"id":"later","name":"Later","command":"true"})).unwrap();
    let script = desk
        .service
        .project_command(desk.project.clone(), command, source, None, None, false)
        .ok()
        .unwrap();
    drop(script);
    desk.service.release_drained_copies();
    recover_actions(&mut desk, None);
    let review = desk.ask(&json!({"op":"review-copies","type":"copy","project":desk.project,"id":id}));
    assert_eq!(review["reply"], "copy-review", "{review}");
}

const ORIGINAL: &str = "t-original";

fn action_in_managed_copy() -> (Desk, Box<ProjectCopy>, PathBuf) {
    let mut desk = desk_in_copy();
    original_folder_thread(&desk, ORIGINAL);
    let id = desk.rows().into_keys().next().unwrap();
    let copy = desk.service.recorded().managed_copy(&desk.project, &id).unwrap();
    let root = desk.dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    desk.service.set_cgroup_root_for_test(root, &mut desk.log);
    let parent = desk.service.place_thread_for_test(ORIGINAL).unwrap();
    let action = parent.join("project-action");
    fs::create_dir(&action).unwrap();
    for dir in [&action, &parent] {
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
    }
    (desk, copy, parent)
}

fn placement_copy(desk: &Desk) -> Value {
    let saved = desk.service.store.saved_groups().unwrap();
    let owner = serde_json::to_value(&saved[ORIGINAL]).unwrap();
    assert_eq!(owner["project"], desk.project);
    owner["copy"].clone()
}

fn prepare_copy_command(
    desk: &mut Desk,
    copy: Box<ProjectCopy>,
) -> Result<crate::actions::project::Script, wire::RequestOutcome> {
    let command = serde_json::from_value(json!({"id":"check","name":"Check","command":"true"})).unwrap();
    desk.service.project_command(
        desk.project.clone(),
        command,
        copy.source.clone(),
        Some(copy),
        Some(ORIGINAL.into()),
        false,
    )
}

#[test]
fn copy_review_keeps_the_reservation_if_the_saved_copy_differs_or_cannot_be_updated() {
    use crate::cgroup::CopyRelease;
    let (mut desk, copy, _) = action_in_managed_copy();
    let id = copy.id.clone();
    drop(prepare_copy_command(&mut desk, copy).ok().unwrap());
    let release = |copy| {
        desk.service
            .store
            .release_group_copy(ORIGINAL, copy, CopyRelease::Thread)
    };
    assert!(!release("another-copy"));
    for refusal in ["IGNORE", "ABORT,'full'"] {
        desk.sql(&format!(
            "CREATE TRIGGER refuse BEFORE UPDATE ON meta WHEN OLD.key='process_group:t-original'
             BEGIN SELECT RAISE({refusal}); END"
        ));
        assert!(!release(&id));
        assert_eq!(placement_copy(&desk), id);
        desk.sql("DROP TRIGGER refuse");
    }
    assert!(release(&id));
    assert_eq!(placement_copy(&desk), Value::Null);
}

#[test]
fn copy_review_never_records_the_destination_of_an_aborted_placement() {
    let (mut desk, copy, _) = action_in_managed_copy();
    desk.sql("CREATE TRIGGER skip_placement BEFORE INSERT ON meta WHEN NEW.key='process_group:t-original' BEGIN SELECT RAISE(IGNORE); END");
    let Err(outcome) = prepare_copy_command(&mut desk, copy) else {
        panic!("placement was not refused")
    };
    let message = serde_json::to_value(outcome.reply.unwrap()).unwrap();
    assert!(
        message["message"].as_str().unwrap().contains("Could not save"),
        "{message}"
    );
    desk.sql("DROP TRIGGER skip_placement");
    desk.service.prepare_work_group(ORIGINAL).unwrap();
    assert_eq!(
        placement_copy(&desk),
        Value::Null,
        "a later turn saved a command that never started"
    );
}

#[test]
fn copy_review_releases_the_destination_when_the_owner_exits_before_delivery() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, copy, parent) = action_in_managed_copy();
    let id = copy.id.clone();
    let script = prepare_copy_command(&mut desk, copy).ok().unwrap();
    assert_eq!(placement_copy(&desk), id);
    desk.service.pending_actions.start_script(91, script, None).unwrap();
    until("the action group to finish", || {
        !desk.service.cgroups.action_uses_copy(&desk.project, &id)
    });
    let action = parent.join("project-action");
    assert_eq!(fs::read_to_string(action.join("cgroup.kill")).unwrap(), "1\n");
    for group in [&action, &parent] {
        for file in ["cgroup.procs", "cgroup.events", "cgroup.kill"] {
            fs::remove_file(group.join(file)).unwrap();
        }
    }
    fs::remove_dir(action).unwrap();
    desk.service.cgroups.remove_if_empty(ORIGINAL);
    assert!(!parent.exists());
    until("the completed action to reach the service", || {
        desk.service.advance_project_scripts(&mut Default::default());
        !desk.service.pending_actions.running_script(ORIGINAL)
    });
    assert_eq!(
        placement_copy(&desk),
        Value::Null,
        "the deleted owner kept its copy reserved"
    );
    let owner = serde_json::to_value(&desk.service.store.saved_groups().unwrap()[ORIGINAL]).unwrap();
    assert_eq!(owner["absent"], true, "a removed placement must not be reused");
    recover_actions(&mut desk, None);
    let review = desk.ask(&json!({"op":"review-copies","type":"copy","project":desk.project,"id":id}));
    assert_eq!(review["reply"], "copy-review", "{review}");
}

fn prepared_copy_group() -> (Desk, PathBuf, PathBuf) {
    let mut desk = desk_in_copy();
    let root = desk.dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    desk.service.set_cgroup_root_for_test(root.clone(), &mut desk.log);
    let group = desk.service.prepare_work_group(PARENT).unwrap().unwrap();
    (desk, root, group)
}

fn occupy_group(group: &Path) {
    fs::create_dir(group).unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
}

fn displaced_copy_group() -> (Desk, PathBuf) {
    let (mut desk, root, group) = prepared_copy_group();
    fs::rename(&group, desk.dir.join("prior")).unwrap();
    occupy_group(&group);
    recover_actions(&mut desk, Some(root));
    assert!(desk.service.cgroups.project_action_running(PARENT));
    (desk, group)
}

#[test]
fn copy_review_goals_check_vacancy_without_an_activity_request() {
    let (mut desk, group) = displaced_copy_group();
    desk.sql(&format!(
        "INSERT INTO project_conversations(project,thread) VALUES('{}','{PARENT}')",
        desk.project
    ));
    let goals = json!({"op":"project-goals","version":crowbar_protocol::lever::GOAL_VERSION,"project":desk.project,"thread":PARENT});
    assert_eq!(desk.ask(&goals)["idle"], false);
    fs::rename(&group, desk.dir.join("other")).unwrap();
    assert_eq!(desk.ask(&goals)["idle"], true);
}

#[test]
fn copy_review_moves_check_vacancy_without_an_activity_request() {
    for recovering in [false, true] {
        let (mut desk, group) = displaced_copy_group();
        assert!(desk.service.idle_for_move(PARENT, recovering, &mut desk.log).is_err());
        fs::rename(&group, desk.dir.join("other")).unwrap();
        desk.service.idle_for_move(PARENT, recovering, &mut desk.log).unwrap();
    }
}

#[test]
fn copy_review_departure_checks_vacancy_without_an_activity_request() {
    let (mut desk, group) = displaced_copy_group();
    assert!(desk.service.check_departure(PARENT, &mut desk.log).is_err());
    fs::rename(&group, desk.dir.join("other")).unwrap();
    desk.service.check_departure(PARENT, &mut desk.log).unwrap();
}

#[test]
fn copy_review_first_message_checks_vacancy_without_an_activity_request() {
    let (mut desk, group) = displaced_copy_group();
    desk.sql(
        "UPDATE thread_launches SET receipt=(
             SELECT json_object('thread_id',id,'title',title,'link','','project_id',project_id,'cwd',cwd,
                'copy_id',copy_id,'copy_path',cwd,'copy_source','','instance',harness_instance,
                'harness_name',harness_name,'model','example','mode',mode,'state','idle')
             FROM threads WHERE id=thread_launches.thread)",
    );
    let send = json!({"op":"send","thread":PARENT,"text":"Read the page."});
    let busy = desk.ask(&send);
    assert_eq!(busy["code"], "working", "{busy}");
    fs::rename(&group, desk.dir.join("other")).unwrap();
    let ready = desk.ask(&send);
    assert_eq!(ready["code"], "invalid-model", "{ready}");
}

#[test]
fn copy_review_finish_and_archive_check_vacancy_without_an_activity_request() {
    for archive in [false, true] {
        let (mut desk, group) = displaced_copy_group();
        fs::rename(&group, desk.dir.join("other")).unwrap();
        if archive {
            let reply = desk.ask(&json!({"op":"preview-project-archive","project":desk.project}));
            assert_eq!(reply["reply"], "project-archive-preview", "{reply}");
        } else {
            let reply = desk.ask(&json!({"op":"finish-thread","thread":PARENT,"turns":0,"finished":true}));
            assert_eq!(reply["reply"], "thread-finished", "{reply}");
        }
    }
}

#[test]
fn copy_review_a_vacant_group_stays_finished_after_replacement_or_loss_of_access() {
    for occupied in [false, true] {
        let (mut desk, root, group) = prepared_copy_group();
        fs::remove_dir(&group).unwrap();
        recover_actions(&mut desk, Some(root.clone()));
        if occupied {
            occupy_group(&group);
            recover_actions(&mut desk, Some(root));
        } else {
            recover_actions(&mut desk, None);
        }
        assert!(!desk.service.processes_using_copy(PARENT));
        assert!(desk.service.prepare_work_group(PARENT).is_err());
        assert!(desk.service.helper_group(PARENT).is_err());
        assert!(!desk.service.cgroups.project_action_running(PARENT));
        let finish = desk.ask(&json!({"op":"finish-thread","thread":PARENT,"turns":0,"finished":true}));
        assert_eq!(finish["reply"], "thread-finished", "{finish}");
        let archive = desk.ask(&json!({"op":"preview-project-archive","project":desk.project}));
        assert_eq!(archive["reply"], "project-archive-preview", "{archive}");
        let id = desk.rows().into_keys().next().unwrap();
        let review = desk.ask(&json!({"op":"review-copies","type":"copy","project":desk.project,"id":id}));
        assert_eq!(review["reply"], "copy-review", "{review}");
    }
}

#[test]
fn copy_review_a_replacement_project_cannot_release_another_folders_destination() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, mut child) = draining_copy_action(desk_in_copy(), false, Some("t-original"));
    let id = desk.rows().into_keys().next().unwrap();
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let before = desk.ask(&request);
    assert_eq!(before["code"], "refused", "{before}");
    let project = group.parent().unwrap().parent().unwrap();
    let prior = desk.dir.join("prior");
    fs::rename(project, &prior).unwrap();
    fs::create_dir(project).unwrap();
    let root = desk.dir.join("groups");
    recover_actions(&mut desk, Some(root));
    let review = desk.ask(&request);
    assert!(child.try_wait().unwrap().is_none());
    let original = prior.join("t-original/project-action");
    assert!(fs::read(original.join("cgroup.kill")).unwrap().is_empty());
    finish_action(&original, child);
    assert_eq!(review["code"], "refused", "{review}");
}

#[test]
fn copy_review_releases_a_nested_vacancy_before_first_review() {
    if !crate::sys::in_reaper_test() {
        return;
    }
    let (mut desk, group, child) = draining_copy_action(desk_in_copy(), false, Some("t-original"));
    let root = desk.dir.join("groups");
    desk.sql("UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:t-original'");
    finish_action(&group, child);
    let sibling = group.with_file_name("job");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("cgroup.events"), "populated 1\n").unwrap();
    let id = desk.rows().into_keys().next().unwrap();
    recover_actions(&mut desk, Some(root));
    let saved = serde_json::to_value(&desk.service.store.saved_groups().unwrap()["t-original"]).unwrap();
    assert!(saved["copy"].is_null(), "{saved}");
    assert!(desk.service.processes_using_copy("t-original"));
    recover_actions(&mut desk, None);
    let request = json!({"op":"review-copies","type":"copy","project":desk.project,"id":id});
    let review = desk.ask(&request);
    assert_eq!(review["reply"], "copy-review", "{review}");
}
