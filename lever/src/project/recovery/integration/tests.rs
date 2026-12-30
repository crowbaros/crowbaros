mod alternatives;
mod checks;
mod finished;
mod goals;
mod interruption;
mod layout;
mod partial;
mod protection;
mod remount;
mod retention;
mod safeguards;

use super::*;
use crate::project::recovery::Ending;
use crowbar_protocol::lever::{
    CopyStart, CreateProjectCopy, DirectoryIdentity, IntegrationAction as Act, IntegrationResult as View,
    ProjectScriptStatus as Status,
};
use proptest::prelude::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

struct Kit {
    root: PathBuf,
    state: PathBuf,
    keeper: Keeper,
    plan: Plan,
}

impl Job {
    fn run(self, mut permit: impl FnMut() -> bool) -> Result<IntegrationResult> {
        self.perform(|_| permit()).map(|completed| completed.result)
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.root.parent().unwrap());
    }
}

impl Kit {
    fn new(files: &[(&str, &[u8])], count: usize) -> Self {
        let outer = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lever-integrate-{}", crate::sys::random_hex(8)));
        let root = outer.join("project");
        let state = outer.join("state");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&state).unwrap();
        for (path, bytes) in files {
            fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            fs::write(root.join(path), bytes).unwrap();
        }
        let project = ActionProject {
            id: "p".into(),
            name: "Book".into(),
            folders: Vec::new(),
            pinned: false,
            icon: Default::default(),
            defaults: Default::default(),
            workspace: String::new(),
            scripts: Vec::new(),
            grants: Vec::new(),
            primary: CopyFolder {
                path: root.to_str().unwrap().into(),
                identity: DirectoryIdentity::at(&root).unwrap().0,
            },
        };
        let mut sources = Vec::new();
        for index in 0..count {
            let request = CreateProjectCopy {
                project: project.id.clone(),
                key: format!("version-{index}"),
                folder: None,
                start: CopyStart::Current,
                branch: None,
                exclude: Vec::new(),
                compare_with: None,
            };
            copies::create(
                &request,
                project.primary.clone(),
                &state,
                &AtomicBool::new(false),
                Instant::now() + copies::TIME_LIMIT,
                &OnceLock::new(),
                |prepared| {
                    let copy = prepared.copy;
                    remember(&state, &copy, &copies::prepared_folder(&copy)?, prepared.paths)?;
                    sources.push(Source {
                        copy: *copy,
                        version: None,
                        thread: Some(format!("t-{index}")),
                        first_turn: None,
                        assignment: None,
                        other_acts: 0,
                        turn_watermark: 0,
                    });
                    Ok(|| Ok(()))
                },
            )
            .unwrap();
        }
        let plan = Plan {
            goal: None,
            goal_points: Vec::new(),
            protected: crate::guidance::project_inputs(crate::factory::ALL_HARNESS_SPECS),
            registered: vec![project.primary.identity.clone()],
            project,
            sources,
            parent: None,
        };
        Self {
            root,
            keeper: Keeper::start(&state).unwrap().0,
            state,
            plan,
        }
    }

    fn restart(&mut self) {
        assert!(self.keeper.settled());
        self.keeper = Keeper::start(&self.state).unwrap().0;
    }

    fn copy(&self, index: usize) -> &Path {
        Path::new(&self.plan.sources[index].copy.working.path)
    }

    fn edit(&self, index: usize, path: &str, bytes: impl AsRef<[u8]>) {
        let file = self.copy(index).join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    fn job(&self, action: Act) -> Job {
        let reports = self
            .plan
            .sources
            .iter()
            .enumerate()
            .filter_map(|(i, source)| {
                let paths = source.assignment.as_ref()?.reported.clone();
                let read: super::super::ReadReports = Arc::new(move |_| {
                    Ok(super::super::Reported {
                        own: paths.clone(),
                        ..Default::default()
                    })
                });
                Some((i, read))
            })
            .collect();
        Job {
            keeper: self.keeper.clone(),
            settlement: Default::default(),
            cancelled: Default::default(),
            plan: self.plan.clone(),
            reports,
            action,
            at: 5,
        }
    }

    fn run(&self, action: Act) -> View {
        self.job(action).run(|| true).unwrap()
    }

    fn copies(&self) -> Vec<String> {
        self.plan.sources.iter().map(|source| source.copy.id.clone()).collect()
    }

    fn compare(&self) -> CopyComparison {
        let View::Compared(result) = self.run(Act::Compare { copies: self.copies() }) else {
            panic!()
        };
        result
    }

    fn preview(&self, selected: &[String]) -> IntegrationPreview {
        let View::Preview(view) = self.run(Act::Preview {
            copies: self.copies(),
            selected: selected.to_vec(),
        }) else {
            panic!()
        };
        view
    }

    fn apply(&self, selected: Vec<String>) -> Act {
        let preview = self.preview(&selected);
        Act::Apply {
            copies: self.copies(),
            selected,
            preview: preview.digest.unwrap(),
        }
    }

    fn all(&self) -> Act {
        self.apply(self.compare().changes.into_iter().map(|change| change.id).collect())
    }

    fn review(&self, point: &str) -> (IntegrationReceipt, IntegrationPreview, bool) {
        let View::Review {
            receipt,
            recovery,
            current,
            ..
        } = self.run(Act::Review { point: point.into() })
        else {
            panic!()
        };
        (receipt, recovery, current)
    }

    fn recover(&self, point: &str) -> IntegrationReceipt {
        let preview = self.review(point).1.digest.unwrap();
        let View::Receipt(receipt) = self.run(Act::Recover {
            point: point.into(),
            preview,
        }) else {
            panic!()
        };
        receipt
    }
}

proptest! {
    #[test]
    fn selecting_all_hunks_reconstructs_exact_bytes(
        lines in proptest::collection::vec("[a-zλ]{0,8}(\r\n|\n)", 0..16),
        replacement in proptest::collection::vec("[a-zλ]{0,8}(\r\n|\n)", 0..16),
        tail in "[α-ω]{0,4}",
    ) {
        let old = lines.concat();
        let new = replacement.concat() + &tail;
        let mut result = old.clone();
        for hunk in merge::split(&old, &new).unwrap().into_iter().rev() {
            result.replace_range(hunk.bytes, &hunk.replacement);
        }
        prop_assert_eq!(result, new);
    }

    #[test]
    fn integration_and_recovery_preserve_edits_to_separate_lines(
        count in 5usize..22, first in 0usize..22, other in 0usize..22,
    ) {
        let (a,b) = (first % count, other % count);
        prop_assume!(a.abs_diff(b) > 1);
        let input: Vec<_> = (0..count).map(|n| format!("line {n}\n")).collect();
        let build = |one: bool,two: bool| {
            let mut lines = input.clone();
            if one { lines[a] = "copy\n".into(); }
            if two { lines[b] = "mine\n".into(); }
            Some(changed(lines.concat().into_bytes(), 0o600))
        };
        let (base, copy, mine, both) = (build(false,false),build(true,false),build(false,true),build(true,true));
        let written = join(base.as_ref(), copy.as_ref(), mine.as_ref()).unwrap();
        let twice = join(base.as_ref(), copy.as_ref(), written.as_ref()).unwrap();
        let reversed = join(copy.as_ref(), base.as_ref(), written.as_ref()).unwrap();
        prop_assert_eq!(entry(written.as_ref()), entry(both.as_ref()));
        prop_assert_eq!(entry(twice.as_ref()), entry(written.as_ref()));
        prop_assert_eq!(entry(reversed.as_ref()), entry(mine.as_ref()));
    }
}

#[test]
fn combine_two_versions_and_keep_the_later_paragraph_and_the_unchosen_picture() {
    let base = "a\nb\nc\nd\ne\nf\ng\n";
    let mut kit = Kit::new(
        &[("code", b"old\n"), ("guide", base.as_bytes()), ("map.png", b"\0map")],
        2,
    );
    kit.edit(0, "code", "first\n");
    kit.edit(1, "code", "second\n");
    kit.edit(0, "guide", "A\nb\nC\nd\ne\nf\ng\n");
    kit.edit(1, "guide", "a\nb\nother\nd\nE\nf\ng\n");
    kit.edit(0, "map.png", b"\0first");
    kit.edit(1, "map.png", b"\0other");
    fs::write(kit.root.join("guide"), "a\nb\nc\nd\ne\nf\nmine\n").unwrap();
    let comparison = kit.compare();
    assert_eq!(comparison.changes.len(), 8, "{comparison:?}");
    assert!(!comparison.incomplete);
    let id = |index: usize, path: &str, line| {
        comparison
            .changes
            .iter()
            .find(|change| change.path == path && change.copy == comparison.sources[index].copy && change.line == line)
            .unwrap()
            .id
            .clone()
    };
    for conflict in [
        [id(0, "map.png", None), id(1, "map.png", None)],
        [id(0, "code", Some(1)), id(1, "code", Some(1))],
        [id(0, "guide", Some(3)), id(1, "guide", Some(3))],
    ] {
        let shown = kit.preview(&conflict);
        assert!(shown.digest.is_none());
        assert!(shown.files[0].conflict.is_some());
    }
    let apply = kit.apply(vec![
        id(1, "code", Some(1)),
        id(0, "guide", Some(1)),
        id(1, "guide", Some(5)),
        id(0, "map.png", None),
    ]);
    assert_eq!(fs::read(kit.root.join("map.png")).unwrap(), b"\0map");
    kit.restart();
    let View::Receipt(receipt) = kit.run(apply.clone()) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    assert_eq!(receipt.sources.len(), 2);
    assert_eq!(receipt.selected.len(), 4);
    assert!(receipt.check.is_none());
    assert_eq!(fs::read(kit.root.join("code")).unwrap(), b"second\n");
    assert_eq!(fs::read(kit.root.join("guide")).unwrap(), b"A\nb\nc\nd\nE\nf\nmine\n");
    assert_eq!(fs::read(kit.root.join("map.png")).unwrap(), b"\0first");
    assert_eq!(fs::read(kit.copy(1).join("map.png")).unwrap(), b"\0other");
    assert_eq!(fs::read(kit.copy(0).join("guide")).unwrap(), b"A\nb\nC\nd\ne\nf\ng\n");
    assert!(kit.job(apply.clone()).run(|| true).is_err());
    fs::write(kit.root.join("guide"), "A\nb\nlater\nd\nE\nf\nmine\n").unwrap();
    for index in 0..2 {
        fs::remove_dir_all(kit.copy(index)).unwrap();
    }
    kit.plan.sources.clear();
    kit.keeper.prune(BTreeSet::new());
    kit.restart();
    assert!(!kit.review(&receipt.point).2);
    assert_eq!(kit.recover(&receipt.point).state, IntegrationState::Recovered);
    assert_eq!(
        fs::read(kit.root.join("guide")).unwrap(),
        b"a\nb\nlater\nd\ne\nf\nmine\n"
    );
    assert_eq!(fs::read(kit.root.join("map.png")).unwrap(), b"\0map");
    assert_eq!(fs::read(kit.root.join("code")).unwrap(), b"old\n");
    assert!(kit.review(&receipt.point).1.digest.is_none());
}

#[test]
fn no_late_edit_or_other_authority_can_use_a_preview() {
    let kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    let apply = kit.all();
    assert!(kit.job(apply.clone()).run(|| false).is_err());
    kit.edit(0, "page", "revised");
    assert!(kit.job(apply.clone()).run(|| true).is_err());
    kit.edit(0, "page", "proposed");
    let path = kit.root.join("page");
    fs::write(&path, "intervening").unwrap();
    assert!(kit.job(apply.clone()).run(|| true).is_err());
    let conflict = kit.preview(&[kit.compare().changes[0].id.clone()]);
    assert!(conflict.digest.is_none());
    fs::write(&path, "start").unwrap();
    let mut agent = kit.job(apply.clone());
    agent.plan.parent = Some("other".into());
    assert!(agent.run(|| true).is_err());
    let mut permits = 0;
    let late = kit
        .job(apply)
        .run(|| {
            permits += 1;
            if permits == 2 {
                fs::write(&path, "just now").unwrap();
            }
            true
        })
        .unwrap();
    let View::Receipt(receipt) = late else { panic!() };
    assert_eq!(receipt.state, IntegrationState::Unchanged);
    assert_eq!(receipt.left, ["page"]);
    assert_eq!(fs::read(&path).unwrap(), b"just now");
    assert!(kit.review(&receipt.point).1.digest.is_none());
}

#[test]
fn a_late_source_edit_or_change_to_an_already_current_selection_stops_the_first_swap() {
    for source_changed in [true, false] {
        let kit = Kit::new(&[("a", b"left"), ("b", b"right")], 1);
        kit.edit(0, "a", "A");
        kit.edit(0, "b", "B");
        fs::write(kit.root.join("b"), "B").unwrap();
        let apply = kit.all();
        let mut permits = 0;
        let result = kit
            .job(apply)
            .run(|| {
                permits += 1;
                if permits == 2 {
                    if source_changed {
                        kit.edit(0, "a", "a later source edit");
                    } else {
                        fs::write(kit.root.join("b"), "a later original edit").unwrap();
                    }
                }
                true
            })
            .unwrap();
        let View::Receipt(receipt) = result else { panic!() };
        assert_eq!(receipt.state, IntegrationState::Unchanged);
        assert_eq!(receipt.left, ["a"]);
        assert!(receipt.written.is_empty());
        assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"left");
        assert_eq!(
            fs::read_to_string(kit.root.join("b")).unwrap(),
            if source_changed { "B" } else { "a later original edit" }
        );
        assert_eq!(
            fs::read_to_string(kit.copy(0).join("a")).unwrap(),
            if source_changed { "a later source edit" } else { "A" }
        );
        assert!(kit.review(&receipt.point).1.digest.is_none());
    }
}

#[test]
fn a_crash_between_swaps_leaves_the_remaining_files_and_recovers_only_the_one_written() {
    let mut kit = Kit::new(&[("a", b"one\ntwo\nthree\n"), ("b", b"two")], 1);
    kit.edit(0, "a", "A\ntwo\nthree\n");
    kit.edit(0, "b", "B");
    let job = kit.job(kit.all());
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut calls = 0;
        let _ = job.run(|| {
            calls += 1;
            assert!(calls < 3);
            true
        });
    }));
    assert!(stopped.is_err());
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"A\ntwo\nthree\n");
    assert_eq!(fs::read(kit.root.join("b")).unwrap(), b"two");
    fs::write(kit.root.join("a"), "A\ntwo\nmine\n").unwrap();
    fs::write(kit.root.join("b"), "also mine").unwrap();
    kit.restart();
    let View::History { receipts, .. } = kit.run(Act::History { before: None }) else {
        panic!()
    };
    let point = &receipts[0].point;
    let (saved, view, _) = kit.review(point);
    assert_eq!(saved.state, IntegrationState::Interrupted);
    assert_eq!(saved.written, ["a"]);
    assert_eq!(saved.left, ["b"]);
    assert_eq!(view.files.len(), 1);
    let old = Act::Recover {
        point: point.clone(),
        preview: view.digest.unwrap(),
    };
    fs::write(kit.root.join("a"), "A\ntwo\nnewer\n").unwrap();
    assert!(kit.job(old).run(|| true).is_err());
    assert_eq!(kit.recover(point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"one\ntwo\nnewer\n");
    assert_eq!(fs::read(kit.root.join("b")).unwrap(), b"also mine");
    assert!(fs::read_dir(&kit.root).unwrap().all(|item| {
        !item
            .unwrap()
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".crowbar-restore-")
    }));
}

#[test]
fn resuming_recovery_never_touches_an_already_restored_path_even_when_it_looks_applied_again() {
    let mut kit = Kit::new(&[("a", b"first"), ("b", b"second")], 1);
    kit.edit(0, "a", "A");
    kit.edit(0, "b", "B");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let point = applied.point;
    let resume = Act::Recover {
        point: point.clone(),
        preview: kit.review(&point).1.digest.unwrap(),
    };
    let mut permits = 0;
    let result = kit
        .job(resume)
        .run(|| {
            permits += 1;
            permits < 3
        })
        .unwrap();
    let View::Receipt(stopped) = result else { panic!() };
    assert_eq!(stopped.state, IntegrationState::Interrupted);
    assert_eq!(stopped.restored, ["a"]);
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"first");
    assert_eq!(fs::read(kit.root.join("b")).unwrap(), b"B");
    fs::write(kit.root.join("a"), "A").unwrap();
    kit.restart();
    let preview = kit.review(&point).1;
    assert_eq!(preview.files.len(), 1);
    assert_eq!(preview.files[0].path, "b");
    let result = kit.recover(&point);
    assert_eq!(result.state, IntegrationState::Recovered);
    assert_eq!(result.restored, ["a", "b"]);
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"A");
    assert_eq!(fs::read(kit.root.join("b")).unwrap(), b"second");
}

#[test]
fn an_older_plain_copy_needs_a_real_start_and_a_first_turn_is_for_personal_review_only() {
    let mut kit = Kit::new(&[("page", b"at publication")], 1);
    let copy = &kit.plan.sources[0].copy;
    let mut book = kit.keeper.open().unwrap();
    book.conn
        .execute("DELETE FROM points WHERE id=?1", [start_id(copy)])
        .unwrap();
    kit.edit(0, "page", "first turn");
    let scope = scope(&copy.working);
    book.save_start(&Start {
        point: "first".into(),
        project: "p".into(),
        at: 1,
        snapshot: Arc::new(history::capture(&scope, &[], LOOK_LIMITS)),
        scope,
        large: Default::default(),
    })
    .unwrap();
    kit.edit(0, "page", "finished");
    let action = Act::Compare { copies: kit.copies() };
    assert!(kit.job(action.clone()).run(|| true).is_err());
    assert_eq!(fs::read(kit.copy(0).join("page")).unwrap(), b"finished");
    kit.plan.sources[0].first_turn = Some("first".into());
    let compared = kit.compare();
    assert!(compared.sources[0].basis.as_ref().unwrap().contains("first turn"));
    assert!(compared.changes[0].detail.contains("-first turn"));
    assert!(compared.changes[0].needs_person.is_some());
    assert!(kit.preview(&[compared.changes[0].id.clone()]).digest.is_none());
    kit.plan.parent = Some("parent".into());
    assert!(kit.job(action).run(|| true).is_err());
}

#[test]
fn a_person_can_restore_a_deletion_and_recovery_never_removes_a_file_whose_permissions_changed() {
    let kit = Kit::new(&[("old", b"book")], 1);
    fs::remove_file(kit.copy(0).join("old")).unwrap();
    kit.edit(0, "new", "chapter");
    let proposed = kit.compare();
    assert!(
        proposed
            .changes
            .iter()
            .any(|edit| edit.kind == ChangeKind::Deleted && edit.needs_person.is_some())
    );
    let View::Receipt(saved) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(saved.state, IntegrationState::Applied);
    assert!(!kit.root.join("old").exists());
    let file = kit.root.join("new");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(kit.review(&saved.point).1.digest.is_none());
    assert_eq!(fs::read(&file).unwrap(), b"chapter");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(kit.recover(&saved.point).state, IntegrationState::Recovered);
    assert!(!file.exists());
    assert_eq!(fs::read(kit.root.join("old")).unwrap(), b"book");
}

#[test]
fn moving_the_destination_or_replacing_a_file_with_a_link_stops_an_apply() {
    let kit = Kit::new(&[("book/text", b"here")], 1);
    kit.edit(0, "book/text", "there");
    let apply = kit.all();
    let moved = kit.state.join("earlier");
    fs::rename(&kit.root, &moved).unwrap();
    fs::create_dir(&kit.root).unwrap();
    assert!(kit.job(apply.clone()).run(|| true).is_err());
    fs::remove_dir(&kit.root).unwrap();
    fs::rename(&moved, &kit.root).unwrap();
    fs::rename(kit.root.join("book"), &moved).unwrap();
    symlink(&moved, kit.root.join("book")).unwrap();
    assert!(kit.job(apply).run(|| true).is_err());
    assert_eq!(fs::read(moved.join("text")).unwrap(), b"here");
}

#[test]
fn only_an_assigned_reported_edit_with_matching_turn_evidence_can_be_selected_by_the_parent() {
    let mut kit = Kit::new(&[("text", b"before"), ("unreported", b"keep"), ("deleted", b"stay")], 1);
    let folder = scope(&kit.plan.sources[0].copy.working);
    let before = Arc::new(history::capture(&folder, &[], LOOK_LIMITS));
    assert!(kit.keeper.save_start(Start {
        point: "turn".into(),
        project: "p".into(),
        at: 1,
        scope: folder.clone(),
        snapshot: before.clone(),
        large: Default::default(),
    }));
    kit.edit(0, "text", "after");
    kit.edit(0, "unreported", "other");
    kit.edit(0, "out-of-scope", "other");
    kit.edit(0, ".settings", "other");
    kit.edit(0, "run", "exit 0");
    fs::set_permissions(kit.copy(0).join("run"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(kit.copy(0).join("deleted")).unwrap();
    let after = history::capture(&folder, &[], LOOK_LIMITS);
    assert!(kit.keeper.save_end("turn".into(), Ending::new(&before, after)));
    let path = |name: &&str| kit.copy(0).join(name).to_string_lossy().into_owned();
    let mut task = Assignment {
        task: "child-work".into(),
        point: "turn".into(),
        parent: "parent".into(),
        turn_id: 1,
        automatic: true,
        expected: ["text", "unreported", ".settings", "deleted", "run"]
            .iter()
            .map(path)
            .collect(),
        reported: ["text", "out-of-scope", ".settings", "deleted", "run"]
            .iter()
            .map(path)
            .collect(),
    };
    kit.plan.sources[0].assignment = Some(task.clone());
    let manual = kit.compare();
    assert_eq!(
        manual.changes.iter().filter(|edit| edit.needs_person.is_none()).count(),
        1
    );
    kit.plan.parent = Some(task.parent.clone());
    let allowed = kit.compare();
    assert_eq!(allowed.changes.len(), 1);
    assert_eq!(allowed.changes[0].path, "text");
    let apply = kit.all();
    let mut without_reports = kit.job(apply.clone());
    without_reports.reports.clear();
    assert!(without_reports.run(|| true).is_err());
    let mut disputed = kit.job(apply.clone());
    disputed.reports.clear();
    let contested = Arc::new(AtomicBool::new(false));
    let reported = task.reported.clone();
    let disputed_file = kit.copy(0).join("text").to_string_lossy().into_owned();
    let late = contested.clone();
    disputed.reports.push((
        0,
        Arc::new(move |_| {
            let mut evidence = super::super::Reported {
                own: reported.clone(),
                ..Default::default()
            };
            if late.load(std::sync::atomic::Ordering::Acquire) {
                evidence
                    .since
                    .entry(disputed_file.clone())
                    .or_default()
                    .insert("other".into());
            }
            Ok(evidence)
        }),
    ));
    assert!(
        disputed
            .run(|| {
                contested.store(true, std::sync::atomic::Ordering::Release);
                true
            })
            .is_err()
    );
    assert_eq!(fs::read(kit.root.join("text")).unwrap(), b"before");
    task.automatic = false;
    kit.plan.sources[0].assignment = Some(task.clone());
    assert!(kit.job(apply.clone()).run(|| true).is_err());
    task.automatic = true;
    kit.plan.sources[0].assignment = Some(task);
    let View::Receipt(applied) = kit.run(apply) else {
        panic!()
    };
    assert_eq!(applied.parent.as_deref(), Some("parent"));
    assert_eq!(fs::read(kit.root.join("text")).unwrap(), b"after");
    assert!(kit.root.join("deleted").exists());
    assert!(!kit.root.join(".settings").exists());
    kit.edit(0, "text", "a late change");
    assert!(kit.job(Act::Compare { copies: kit.copies() }).run(|| true).is_err());
}

fn checking(kit: &Kit, applied: &IntegrationReceipt) -> (Check, ProjectScriptRun) {
    let check = Check {
        goal_revision: kit.plan.goal.as_ref().map(|goal| goal.current_revision),
        keeper: kit.keeper.clone(),
        point: applied.point.clone(),
        parent: None,
        registered: kit.plan.registered.clone(),
        revision: kit.plan.project.revision().unwrap(),
        at: 6,
        readable_at_start: None,
    };
    let run = ProjectScriptRun {
        run_id: "test".into(),
        request_id: None,
        project: "p".into(),
        script_id: "book".into(),
        name: "Check book".into(),
        command: "check".into(),
        cwd: applied.destination.path.clone(),
        thread_id: None,
        setup: false,
        status: Status::Starting,
        elapsed_ms: 0,
        stdout: "private output".into(),
        stderr: String::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        stdout_omitted_bytes: 0,
        stderr_omitted_bytes: 0,
        exit_code: None,
        signal: None,
        diagnostic: None,
    };
    (check, run)
}

#[test]
fn the_check_belongs_to_the_actual_destination_and_cannot_claim_changed_files() {
    let mut kit = Kit::new(&[("text", b"before")], 1);
    kit.edit(0, "text", "after");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let (mut check, mut run) = checking(&kit, &applied);
    assert!(check.record(&run, &kit.plan.sources[0].copy.working).is_err());
    check.record(&run, &applied.destination).unwrap();
    run.status = Status::Failed;
    run.exit_code = Some(1);
    check.record(&run, &applied.destination).unwrap();
    kit.restart();
    let (saved, _, current) = kit.review(&applied.point);
    assert_eq!(saved.state, IntegrationState::Applied);
    assert!(current);
    assert_eq!(saved.check.as_ref().unwrap().status, Status::Failed);
    assert!(!serde_json::to_string(&saved).unwrap().contains("private output"));
    run.run_id = "second".into();
    run.status = Status::Starting;
    check.record(&run, &applied.destination).unwrap();
    fs::write(kit.root.join("text"), "changed").unwrap();
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    assert!(check.record(&run, &applied.destination).is_err());
    let (saved, view, current) = kit.review(&applied.point);
    let changed = saved.check.unwrap();
    assert!(changed.changed);
    assert_eq!(changed.status, Status::Failed);
    assert!(!current);
    assert!(view.digest.is_none());
    assert!(view.files[0].conflict.is_some());
}
