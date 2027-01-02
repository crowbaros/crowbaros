use super::removal::work;
use super::repository::{at, delegate, git, put};
use super::*;
use crate::project::Folder;
use crate::project::history::{Scope, TimeLimits, capture};
use crate::project::recovery::{Keeper, Start, copy::SavedStart};
use crowbar_protocol::lever::{CopyWork, RecoveryStart};
use proptest::prelude::*;
use std::sync::Arc;

fn earlier() -> CreateProjectCopy {
    CreateProjectCopy {
        start: CopyStart::RecoveryPoint(RecoveryStart {
            thread: "t-book".into(),
            turn: 1,
        }),
        ..request()
    }
}

fn recorded(fixture: &Fixture, task: bool) -> CopySource {
    recorded_in(fixture, task, Vec::new())
}

fn recorded_in(fixture: &Fixture, task: bool, registered: Vec<String>) -> CopySource {
    let source = if task {
        delegate(&fixture.source)
    } else {
        folder(&fixture.source).into()
    };
    saved_at(fixture, source, registered)
}

fn saved_at(fixture: &Fixture, mut source: CopySource, registered: Vec<String>) -> CopySource {
    let scope = Scope {
        cwd: source.read().path.clone(),
        folders: vec![Folder {
            path: source.read().path.clone(),
            identity: source.read().identity.clone(),
        }],
        excluded: BTreeSet::new(),
        excluded_identities: BTreeSet::new(),
    };
    let (keeper, _) = Keeper::start(&fixture.state).unwrap();
    let mut snapshot = capture(&scope, &[], TimeLimits::new(TIME_LIMIT, TIME_LIMIT));
    assert!(keeper.save_start(Start {
        point: "point".into(),
        project: earlier().project,
        at: 1,
        scope: scope.clone(),
        large: snapshot.take_large(),
        snapshot: Arc::new(snapshot),
    }));
    source.saved = Some(
        Arc::new(SavedStart {
            point: "point".into(),
            scope,
            registered,
        })
        .reader(keeper),
    );
    source
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    #[test]
    fn saved_files_depend_on_the_point_and_exclusions_only(
        entries in prop::collection::vec((prop::option::of(prop::collection::vec(any::<u8>(), 0..64)),
            prop::option::of(prop::collection::vec(any::<u8>(), 0..64)), any::<bool>(), any::<bool>()), 1..16)
    ) {
        let fixture = Fixture::new();
        let path = |i| format!("pages/{}/draft-{i}", i % 3);
        let mut ask = earlier();
        for (i, (before, _, excluded, _)) in entries.iter().enumerate() {
            if let Some(bytes) = before {
                let file = fixture.source.join(path(i));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, bytes).unwrap();
            }
            if *excluded {
                ask.exclude.push(path(i));
            }
        }
        let source = recorded(&fixture, false);
        let mut ignore = String::new();
        for (i, (before, after, _, hidden)) in entries.iter().enumerate() {
            let file = fixture.source.join(path(i));
            if let Some(bytes) = after {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, bytes).unwrap();
            } else if before.is_some() {
                fs::remove_file(file).unwrap();
            }
            if *hidden {
                ignore.push_str(&path(i));
                ignore.push('\n');
            }
        }
        fs::write(fixture.source.join(".gitignore"), ignore).unwrap();
        let mut dest = PathBuf::new();
        fixture.copy(&ask, source, |copy| {
            dest = copy.working.path.into();
            Ok(())
        }).unwrap();
        prop_assert!(!dest.join(".gitignore").exists());
        prop_assert_eq!(fs::read(dest.join("page")).unwrap(), b"original");
        for (i, (before, after, excluded, hidden)) in entries.iter().enumerate() {
            let expected = if *excluded || *hidden { None } else { before.as_ref() };
            let copied = fs::read(dest.join(path(i))).ok();
            let original = fs::read(fixture.source.join(path(i))).ok();
            prop_assert_eq!(copied.as_ref(), expected);
            prop_assert_eq!(original.as_ref(), after.as_ref());
        }
    }
}

#[test]
fn a_recovery_point_cannot_change_the_rules_a_delegate_works_under() {
    let name = ".claude/settings.json";
    for (before, after) in [(None, Some("{}")), (Some("{}"), None), (Some("{}"), Some("{ }"))] {
        let fixture = Fixture::new();
        if let Some(body) = before {
            put(&fixture.source, name, body);
        }
        let source = recorded(&fixture, true);
        if let Some(body) = after {
            put(&fixture.source, name, body);
        } else {
            fs::remove_file(fixture.source.join(name)).unwrap();
        }
        let error = fixture.copy(&earlier(), source, |_| panic!("published")).unwrap_err();
        assert!(error.message().contains("can limit"), "{error:?}");
        fixture.empty();
    }
}

#[test]
fn a_recovery_point_cannot_reintroduce_a_script_the_harness_would_run() {
    let fixture = Fixture::new();
    let hooks = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"sh $CLAUDE_PROJECT_DIR/scripts/guard.sh"}]}]}}"#;
    put(&fixture.source, ".claude/settings.json", hooks);
    put(&fixture.source, "scripts/guard.sh", "old");
    let mut source = recorded(&fixture, true);
    let task = source.task.as_mut().unwrap();
    task.settings = crate::factory::describe(crowbar_protocol::lever::HarnessKind::ClaudeCode).settings_files;
    fs::remove_file(fixture.source.join("scripts/guard.sh")).unwrap();
    let error = fixture.copy(&earlier(), source, |_| panic!("published")).unwrap_err();
    assert!(error.message().contains("scripts/guard.sh"), "{error:?}");
    fixture.empty();
}

fn claude(fixture: &Fixture, free: bool) -> CopySource {
    let mut source = recorded(fixture, true);
    let task = source.task.as_mut().unwrap();
    task.settings = crate::factory::describe(crowbar_protocol::lever::HarnessKind::ClaudeCode).settings_files;
    task.acts_freely = free;
    source
}

#[test]
fn a_saved_delegate_checks_the_script_resolved_from_the_staged_folder() {
    let fixture = Fixture::new();
    let hooks = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"sh $CLAUDE_PROJECT_DIR/scripts/tools/../guard.sh"}]}]}}"#;
    put(&fixture.source, ".claude/settings.json", hooks);
    put(&fixture.source, "scripts/guard.sh", "old");
    fs::create_dir(fixture.source.join("scripts/tools")).unwrap();
    let source = claude(&fixture, true);
    fs::remove_file(fixture.source.join("scripts/guard.sh")).unwrap();
    let result = fixture.made(&earlier(), source);
    assert!(
        result.as_ref().is_err_and(|error| error.message().contains("guard.sh")),
        "{result:?}"
    );
    fixture.empty();
}

#[test]
fn a_saved_hook_cannot_gain_or_lose_a_required_intermediate_directory() {
    for present_at_start in [true, false] {
        let fixture = Fixture::new();
        let hooks = r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"sh sub/a/../b/guard.sh"}]}]}}"#;
        put(&fixture.source, ".claude/settings.json", hooks);
        put(&fixture.source, "sub/b/guard.sh", "same");
        let intermediate = fixture.source.join("sub/a");
        if present_at_start {
            fs::create_dir(&intermediate).unwrap();
        }
        let source = claude(&fixture, true);
        if present_at_start {
            fs::remove_dir(&intermediate).unwrap();
        } else {
            fs::create_dir(&intermediate).unwrap();
        }
        let error = fixture.made(&earlier(), source).unwrap_err();
        assert!(error.message().contains("guard.sh"), "{error:?}");
        fixture.empty();
    }
}

#[test]
fn the_saved_guard_must_still_be_allowed_and_runnable_as_before() {
    use std::os::unix::fs::PermissionsExt;
    let file = "scripts/guard.sh";
    for change in ["none", "edit", "mode", "ignored", "excluded"] {
        let fixture = Fixture::repository();
        git(&fixture.source, &["config", "core.filemode", "false"]);
        let hooks =
            r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"scripts/tools/../guard.sh"}]}]}}"#;
        put(&fixture.source, ".claude/settings.json", hooks);
        put(&fixture.source, file, "saved");
        fs::create_dir(fixture.source.join("scripts/tools")).unwrap();
        let source = claude(&fixture, true);
        let mut request = earlier();
        match change {
            "edit" => put(&fixture.source, file, "other"),
            "mode" => fs::set_permissions(fixture.source.join(file), fs::Permissions::from_mode(0o700)).unwrap(),
            "ignored" => put(&fixture.source, ".gitignore", file),
            "excluded" => request.exclude.push(file.into()),
            _ => {}
        }
        let result = fixture.made(&request, source);
        if change == "none" {
            let copy = result.unwrap();
            assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"saved");
        } else {
            let error = result.unwrap_err();
            assert!(error.message().contains(file), "{change}: {error:?}");
            fixture.empty();
        }
    }
}

#[test]
fn a_saved_delegate_leaves_out_links_and_ignored_files_that_guard_nothing() {
    for free in [true, false] {
        let fixture = Fixture::new();
        put(&fixture.source, ".gitignore", ".claude/ignored\n");
        put(&fixture.source, ".claude/ignored", "omit");
        put(&fixture.source, ".claude/skills/draft", "draft");
        symlink("draft", fixture.source.join(".claude/skills/link")).unwrap();
        let source = claude(&fixture, free);
        let copy = fixture.made(&earlier(), source).unwrap();
        assert!(!at(&copy).join(".claude/ignored").exists());
        assert!(at(&copy).join(".claude/skills/link").symlink_metadata().is_err());
        assert_eq!(fs::read(at(&copy).join(".claude/skills/draft")).unwrap(), b"draft");
        for reason in [CopyExclusion::Link, CopyExclusion::Ignored] {
            assert!(
                copy.exclusions
                    .iter()
                    .any(|left| left.reason == reason && left.count == 1)
            );
        }
    }
}

#[test]
fn a_saved_delegate_applies_the_parents_limits_to_changed_optional_skills() {
    for free in [true, false] {
        let fixture = Fixture::new();
        let skill = ".claude/skills/draft/SKILL.md";
        put(&fixture.source, skill, "saved");
        let source = claude(&fixture, free);
        put(&fixture.source, skill, "current");
        let result = fixture.made(&earlier(), source);
        if free {
            assert_eq!(fs::read(at(&result.unwrap()).join(skill)).unwrap(), b"saved");
        } else {
            assert!(result.unwrap_err().message().contains(skill));
            fixture.empty();
        }
        assert_eq!(fs::read(fixture.source.join(skill)).unwrap(), b"current");
    }
}

#[test]
fn a_saved_delegate_explains_why_ignored_settings_cannot_come_from_live_files() {
    let fixture = Fixture::repository();
    let name = ".claude/settings.local.json";
    put(&fixture.source, ".gitignore", name);
    fixture.commit("first");
    put(&fixture.source, name, "{}");
    let error = fixture.made(&earlier(), claude(&fixture, true)).unwrap_err();
    let said = error.message();
    assert!(
        said.contains(name) && said.contains("recovery point") && said.contains("current work"),
        "{said}"
    );
    fixture.empty();
    assert_eq!(fs::read(fixture.source.join(name)).unwrap(), b"{}");
}

#[test]
fn tracked_links_do_not_make_an_ignored_file_part_of_a_saved_start() {
    for ignored_when_saved in [true, false] {
        let fixture = Fixture::repository();
        let root = &fixture.source;
        fs::create_dir(root.join("out")).unwrap();
        symlink("../page", root.join("out/link")).unwrap();
        if ignored_when_saved {
            put(root, ".gitignore", "out/\n");
        }
        fixture.commit("link");
        fs::remove_file(root.join("out/link")).unwrap();
        put(root, "out/link", "omit this file");
        let blob = git(root, &["hash-object", "--no-filters", "out/link"]);
        let source = recorded(&fixture, true);
        let saved = source.saved.as_ref().unwrap()(&earlier().project, source.read()).unwrap();
        assert_eq!(saved.entries.contains_key(Path::new("out/link")), !ignored_when_saved);
        drop(saved);
        put(root, ".gitignore", "out/\n");
        let copy = fixture.made(&earlier(), source).unwrap();
        assert!(!at(&copy).join("out").exists());
        let objects = git(
            at(&copy),
            &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"],
        );
        assert!(!objects.contains(&blob));
        assert_eq!(fs::read(root.join("out/link")).unwrap(), b"omit this file");
    }
}

#[test]
fn a_tracked_generated_skill_cannot_fill_a_gap_in_the_saved_delegate_limits() {
    for free in [false, true] {
        let fixture = Fixture::repository();
        let skill = ".claude/skills/build/SKILL.md";
        put(&fixture.source, skill, "generated");
        fixture.commit("first");
        let result = fixture.made(&earlier(), claude(&fixture, free));
        if free {
            assert!(!at(&result.unwrap()).join(skill).exists());
        } else {
            let error = result.unwrap_err();
            assert!(
                error.message().contains(skill) && error.message().contains("current work"),
                "{error:?}"
            );
            fixture.empty();
        }
        assert_eq!(fs::read(fixture.source.join(skill)).unwrap(), b"generated");
    }
}

#[test]
fn saved_git_files_do_not_require_resolving_conflicts_in_the_original_index() {
    let fixture = Fixture::repository();
    let root = &fixture.source;
    put(root, "chapter", "draft");
    let base = fixture.commit("first");
    let source = recorded(&fixture, false);
    put(root, "chapter", "ours");
    let ours = fixture.commit("ours");
    put(root, "chapter", "theirs");
    let theirs = fixture.commit("theirs");
    git(root, &["read-tree", "--reset", &ours]);
    git(root, &["read-tree", "-i", "-m", &base, &ours, &theirs]);
    assert!(!git(root, &["ls-files", "-u"]).is_empty());
    let before = fs::read(root.join(".git/index")).unwrap();
    let conflict = fixture.made(&request(), folder(root)).unwrap_err();
    assert!(conflict.message().contains("conflicts"), "{conflict:?}");
    fixture.empty();
    let copy = fixture.made(&earlier(), source).unwrap();
    assert_eq!(fs::read(at(&copy).join("chapter")).unwrap(), b"draft");
    assert!(git(at(&copy), &["status", "--porcelain"]).is_empty());
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), before);
    assert_eq!(fs::read(root.join("chapter")).unwrap(), b"theirs");
}

#[test]
fn saved_git_files_keep_the_projects_mode_and_exclude_rules_for_new_work() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::repository();
    let source = &fixture.source;
    fixture.commit("first");
    let from = recorded(&fixture, true);
    put(source, ".git/info/exclude", "*.tmp\n");
    git(source, &["config", "core.filemode", "false"]);
    let copy = fixture.made(&earlier(), from).unwrap();
    let root = at(&copy);
    fs::set_permissions(root.join("page"), fs::Permissions::from_mode(0o700)).unwrap();
    put(root, "cache.tmp", "build");
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert_eq!(git(root, &["config", "core.filemode"]), "false");
    assert_eq!(fs::read(root.join(".git/info/exclude")).unwrap(), b"*.tmp\n");
}

#[test]
fn saved_git_files_are_reviewed_without_counting_levers_own_commit() {
    for task in [false, true] {
        let fixture = Fixture::repository();
        fixture.commit("first");
        put(&fixture.source, "idea", "draft");
        let copy = fixture.made(&earlier(), recorded(&fixture, task)).unwrap();
        let start = git(at(&copy), &["rev-parse", "HEAD"]);
        assert_eq!(copy.git.as_ref().unwrap().start_revision.as_ref(), Some(&start));
        assert_eq!(work(&copy), (vec![], vec![]));
        fs::remove_file(fixture.source.join("idea")).unwrap();
        assert_eq!(work(&copy), (vec!["idea".to_owned()], vec![]));
        put(at(&copy), "page", "new");
        git(at(&copy), &["commit", "-am", "new"]);
        let edit = git(at(&copy), &["rev-parse", "HEAD"]);
        assert_eq!(work(&copy).1, [edit]);
    }
}

#[test]
fn a_recovery_point_does_not_cross_a_link_a_new_repository_or_another_registered_folder() {
    for kind in ["link", "git", "registered"] {
        let fixture = Fixture::new();
        put(&fixture.source, "pages/text", "draft");
        let pages = fixture.source.join("pages");
        let registered = if kind == "registered" {
            vec![folder(&pages).identity]
        } else {
            Vec::new()
        };
        let source = recorded_in(&fixture, false, registered);
        match kind {
            "link" => {
                let moved = fixture.root.join("moved");
                fs::rename(&pages, &moved).unwrap();
                symlink(moved, pages).unwrap();
            }
            "git" => fs::create_dir(pages.join(".git")).unwrap(),
            _ => {}
        }
        assert!(fixture.copy(&earlier(), source, |_| panic!("published")).is_err());
        fixture.empty();
    }
}

#[test]
fn a_cancelled_or_unsaved_copy_leaves_the_point_and_later_edits_for_a_retry() {
    for stop in [false, true] {
        let fixture = Fixture::new();
        put(&fixture.source, "idea", "before");
        let source = recorded(&fixture, false);
        put(&fixture.source, "idea", "later");
        let mut retry = CopySource::from(source.project.clone());
        retry.saved.clone_from(&source.saved);
        let result = fixture.copy(&earlier(), source, |copy| {
            assert!(!Path::new(&copy.working.path).exists());
            if stop {
                fixture.cancel.store(true, Ordering::Relaxed);
                Ok(())
            } else {
                Err(io::Error::from(io::ErrorKind::StorageFull).into())
            }
        });
        if stop {
            assert_eq!(result, Err(ProjectError::Cancelled));
        } else {
            assert_eq!(result.unwrap_err().message(), NO_SPACE);
        }
        fixture.empty();
        fixture.cancel.store(false, Ordering::Relaxed);
        let copy = fixture.made(&earlier(), retry).unwrap();
        assert_eq!(fs::read(Path::new(&copy.working.path).join("idea")).unwrap(), b"before");
        assert_eq!(fs::read(fixture.source.join("idea")).unwrap(), b"later");
    }
}

#[test]
fn a_saved_copy_keeps_files_private_when_ignore_rules_change_before_publication() {
    for (rule, task) in [(".gitignore", false), (".git/info/exclude", true)] {
        let fixture = if task { Fixture::repository() } else { Fixture::new() };
        put(&fixture.source, "draft", "saved");
        let source = recorded(&fixture, task);
        put(&fixture.source, "draft", "later");
        let mut saved = None;
        let deadline = Instant::now() + TIME_LIMIT;
        let result = make(
            &earlier(),
            &source,
            &fixture.state,
            (&fixture.cancel, deadline),
            &OnceLock::new(),
            |prepared| {
                let copy = prepared.copy;
                let stage = prepared_folder(&copy)?;
                assert_eq!(fs::read(Path::new(&stage.path).join("draft"))?, b"saved");
                crate::project::recovery::integration::remember(&fixture.state, &copy, &stage, prepared.paths)?;
                saved = Some(copy);
                Ok(|| Ok(()))
            },
            |state| {
                put(&fixture.source, rule, "draft\n");
                rustix::fs::syncfs(state)
            },
        );
        let copy = saved.unwrap();
        assert!(!at(&copy).exists(), "published despite {rule}");
        assert!(result.err().unwrap().message().contains("changed"));
        let retry = recover(&copy, deadline, source.saved.as_ref(), || Ok(()));
        assert!(retry.unwrap_err().message().contains("changed"));
        assert!(!at(&copy).exists());
        assert_eq!(fs::read(fixture.source.join("draft")).unwrap(), b"later");
        let stage = prepared_folder(&copy).unwrap();
        assert_eq!(fs::read(Path::new(&stage.path).join("draft")).unwrap(), b"saved");
    }
}

#[test]
fn a_saved_copy_refuses_changed_rules_during_the_inventory_read_or_publication_permit() {
    fn exclude(root: &Path, rule: &str) {
        if rule == ".git/index" {
            git(root, &["rm", "--cached", "-q", "draft"]);
        } else {
            put(root, rule, "draft\n");
        }
    }

    let mut published = Vec::new();
    for retry in [false, true] {
        for (rule, during_read) in [
            (".git/info/exclude", true),
            (".git/index", true),
            (".git/info/exclude", false),
            (".git/index", false),
            (".gitignore", false),
            ("notes/.gitignore", false),
        ] {
            let fixture = Fixture::repository();
            let root = &fixture.source;
            put(root, "draft", "saved");
            put(root, "notes/draft", "saved");
            if rule == ".git/index" {
                git(root, &["add", "draft"]);
                put(root, ".gitignore", "/draft\n");
            }
            let mut source = recorded(&fixture, false);
            let read = source.saved.take().unwrap();
            let recorded = Arc::new(AtomicBool::new(false));
            let saved = Arc::clone(&recorded);
            source.saved = Some(Arc::new(move |project, folder| {
                let files = read(project, folder)?;
                if during_read && saved.load(Ordering::Relaxed) {
                    exclude(Path::new(&folder.path), rule);
                }
                Ok(files)
            }));
            let permit = || {
                if !during_read {
                    exclude(root, rule);
                }
                Ok(())
            };
            let deadline = Instant::now() + TIME_LIMIT;
            let mut saved = None;
            let first = make(
                &earlier(),
                &source,
                &fixture.state,
                (&fixture.cancel, deadline),
                &OnceLock::new(),
                |prepared| {
                    let copy = prepared.copy;
                    crate::project::recovery::integration::remember(
                        &fixture.state,
                        &copy,
                        &prepared_folder(&copy)?,
                        prepared.paths,
                    )?;
                    saved = Some(copy);
                    recorded.store(true, Ordering::Relaxed);
                    Ok(permit)
                },
                |state| {
                    if retry {
                        Err(rustix::io::Errno::IO)
                    } else {
                        rustix::fs::syncfs(state)
                    }
                },
            );
            let copy = saved.unwrap();
            let result = if retry {
                assert_eq!(first.err(), Some(ProjectError::from(rustix::io::Errno::IO)));
                recover(&copy, deadline, source.saved.as_ref(), permit)
            } else {
                first.map(drop)
            };
            if at(&copy).exists() {
                published.push((rule, during_read, retry));
            } else {
                let error = result.unwrap_err();
                assert!(error.message().contains("changed"), "{error:?}");
                assert_eq!(prepared_folder(&copy).unwrap().identity, copy.working.identity);
            }
            assert_eq!(fs::read(root.join("draft")).unwrap(), b"saved");
        }
    }
    assert!(
        published.is_empty(),
        "published despite a change (rule, during read, retry): {published:?}"
    );
}

fn change_during_permission(fixture: &Fixture, source: CopySource, change: impl FnOnce()) -> Result<Box<ProjectCopy>> {
    let mut saved = None;
    let granted = std::cell::Cell::new(false);
    let result = create(
        &earlier(),
        source,
        &fixture.state,
        &fixture.cancel,
        Instant::now() + TIME_LIMIT,
        &OnceLock::new(),
        |prepared| {
            saved = Some(prepared.copy);
            Ok(|| {
                change();
                granted.set(true);
                Ok(())
            })
        },
    );
    assert!(granted.get(), "{:?}", result.err());
    let copy = saved.unwrap();
    assert_eq!(at(&copy).is_dir(), result.is_ok());
    result.map(|_| copy)
}

#[test]
fn a_saved_delegate_watches_live_limits_outside_the_saved_inventory() {
    for path in [
        ".claude/settings.json",
        ".claude/settings.local.json",
        "scripts/guard.sh",
        ".claude/commands/check.md",
    ] {
        let fixture = Fixture::repository();
        let root = &fixture.source;
        if path == "scripts/guard.sh" {
            put(
                root,
                ".claude/settings.json",
                r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"scripts/guard.sh"}]}]}}"#,
            );
        }
        if path.ends_with("local.json") {
            put(root, ".gitignore", ".claude/\n");
        }
        let source = claude(&fixture, !path.ends_with(".md"));
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        let result = change_during_permission(&fixture, source, || {
            put(root, path, r#"{"permissions":{"deny":["Bash(*)"]}}"#);
        });
        assert!(result.is_err(), "published after adding {path}");
    }
}

#[test]
fn a_saved_delegate_watches_limits_in_its_working_folder_and_outside_the_project() {
    use crowbar_protocol::lever::HarnessKind;
    for location in ["working", "ancestor", "repository", "person", "personal folder"] {
        let mut fixture = Fixture::new();
        let sub = fixture.source.join("sub");
        put(&sub, "page", "original");
        if location == "repository" {
            git(&fixture.source, &["init", "-q", "-b", "main"]);
        }
        if matches!(location, "ancestor" | "repository") {
            fixture.source = sub.clone();
        }
        let mut source = claude(&fixture, true);
        let task = source.task.as_mut().unwrap();
        let path = match location {
            "working" => {
                task.from = folder(&sub);
                sub.join(".claude/settings.json")
            }
            "ancestor" => {
                task.settings = crate::factory::describe(HarnessKind::OpenCode).settings_files;
                fixture.source.parent().unwrap().join("opencode.json")
            }
            "repository" => {
                task.settings = crate::factory::describe(HarnessKind::Codex).settings_files;
                fixture.source.parent().unwrap().join(".codex/config.toml")
            }
            _ => {
                let personal = fixture.root.join("person");
                let path = personal.join("settings.json");
                task.person
                    .files
                    .push(if location == "person" { path.clone() } else { personal });
                path
            }
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if location == "person" {
            fs::write(&path, "{}").unwrap();
        }
        let result = change_during_permission(&fixture, source, || {
            let body = match location {
                "repository" => r#"sandbox_mode = "read-only""#.to_owned(),
                "ancestor" => r#"{"permission":{"bash":"deny"}}"#.to_owned(),
                _ => format!(
                    r#"{{"permissions":{{"deny":["Read({}/**)"]}}}}"#,
                    fixture.source.display()
                ),
            };
            fs::write(&path, body).unwrap();
        });
        assert!(result.is_err(), "published after changing {location} settings");
    }
}

#[test]
fn a_saved_delegate_inside_a_managed_copy_rechecks_its_projects_repository_boundary() {
    let fixture = Fixture::repository();
    git(&fixture.root, &["init", "-q", "-b", "main"]);
    put(&fixture.root, ".codex/config.toml", r#"sandbox_mode = "read-only""#);
    let first = fixture.made(&request(), folder(&fixture.source)).unwrap();
    let mut source = super::repository::below(&first);
    source.task.as_mut().unwrap().settings =
        crate::factory::describe(crowbar_protocol::lever::HarnessKind::Codex).settings_files;
    let source = saved_at(&fixture, source, Vec::new());
    let result = change_during_permission(&fixture, source, || {
        fs::rename(fixture.source.join(".git"), fixture.root.join("moved")).unwrap();
    });
    assert!(result.is_err(), "published after losing the original project boundary");
}

#[test]
fn a_saved_delegate_cannot_lose_a_guard_that_appears_above_the_project_during_permission() {
    let fixture = Fixture::repository();
    put(
        &fixture.source,
        ".claude/settings.json",
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"sh $CLAUDE_PROJECT_DIR/../guard.sh"}]}]}}"#,
    );
    let source = claude(&fixture, true);
    let result = change_during_permission(&fixture, source, || {
        put(&fixture.root, "guard.sh", "exit 1");
    });
    assert!(result.is_err(), "published without the guard above the project");
}

#[test]
fn a_saved_delegate_rechecks_a_personal_settings_link_during_permission() {
    for (exists, change) in [(false, false), (false, true), (true, true)] {
        let fixture = Fixture::repository();
        let personal = fixture.root.join("person");
        let dotfiles = fixture.root.join("dotfiles");
        fs::create_dir(&personal).unwrap();
        fs::create_dir(&dotfiles).unwrap();
        let link = personal.join("settings.json");
        let target = dotfiles.join("limits.json");
        symlink("../dotfiles/limits.json", &link).unwrap();
        if exists {
            fs::write(&target, "{}").unwrap();
        }
        let mut source = claude(&fixture, true);
        source.task.as_mut().unwrap().person.files.push(link);
        let result = change_during_permission(&fixture, source, || {
            if !change {
                return;
            }
            let body = format!(
                r#"{{"permissions":{{"deny":["Read({}/**)"]}}}}"#,
                fixture.source.display()
            );
            put(&dotfiles, "new", body);
            fs::rename(dotfiles.join("new"), target).unwrap();
        });
        assert_eq!(result.is_err(), change, "target existed: {exists}, changed: {change}");
    }
}

fn personal_link(fixture: &Fixture, name: &str) -> (CopySource, PathBuf) {
    let agents = fixture.root.join("agents");
    let dotfiles = fixture.root.join("dotfiles");
    fs::create_dir(&agents).unwrap();
    fs::create_dir(&dotfiles).unwrap();
    symlink("../dotfiles/team", agents.join(name)).unwrap();
    symlink("loop", agents.join("loop")).unwrap();
    let mut source = recorded(fixture, true);
    let task = source.task.as_mut().unwrap();
    task.settings = crate::factory::describe(crowbar_protocol::lever::HarnessKind::OpenCode).settings_files;
    task.person.files.push(agents);
    (source, dotfiles.join("team"))
}

#[test]
fn a_saved_delegate_checks_personal_links_that_resolve_to_settings_folders() {
    for (exists, appears) in [(false, false), (false, true), (true, true), (true, false)] {
        let fixture = Fixture::new();
        let (source, target) = personal_link(&fixture, if exists { "notes.txt" } else { "team" });
        if exists {
            fs::write(&target, "notes").unwrap();
        }
        let result = change_during_permission(&fixture, source, || {
            if appears {
                if exists {
                    fs::remove_file(&target).unwrap();
                }
                let rule = format!(
                    "---\npermission:\n  read:\n    \"{}/**\": \"deny\"\n---\n",
                    fixture.source.display()
                );
                put(&target, "careful.md", rule);
            } else if exists {
                fs::write(&target, "edited notes").unwrap();
            }
        });
        assert_eq!(
            result.is_err(),
            appears,
            "target existed: {exists}, folder appeared: {appears}"
        );
    }
}

#[test]
fn a_saved_delegate_skips_unreadable_notes_linked_from_a_settings_folder() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let (source, target) = personal_link(&fixture, "notes.txt");
    fs::write(&target, "notes").unwrap();
    fs::set_permissions(target, fs::Permissions::from_mode(0o000)).unwrap();
    change_during_permission(&fixture, source, || {}).unwrap();
}

fn edit_through_another_name(fixture: &Fixture, path: &str, contents: &[u8]) {
    let alias = fixture.root.join("alias");
    fs::hard_link(fixture.source.join(path), &alias).unwrap();
    fs::write(&alias, contents).unwrap();
    fs::remove_file(alias).unwrap();
}

#[test]
fn a_saved_copy_rechecks_exclusions_edited_through_another_hard_link() {
    let mut published = Vec::new();
    for retry in [false, true] {
        for rule in [".gitignore", "notes/.gitignore", ".git/info/exclude", ".git/index"] {
            let fixture = Fixture::repository();
            let root = &fixture.source;
            fixture.commit("first");
            put(root, "draft", "saved");
            put(root, "notes/draft", "saved");
            let next = if rule == ".git/index" {
                git(root, &["add", "draft"]);
                let tracked = fs::read(root.join(rule)).unwrap();
                git(root, &["rm", "--cached", "-q", "draft"]);
                let next = fs::read(root.join(rule)).unwrap();
                put(root, rule, tracked);
                put(root, ".gitignore", "/draft\n");
                next
            } else {
                put(root, rule, "");
                b"draft\n".to_vec()
            };
            let source = recorded(&fixture, false);
            let change = || edit_through_another_name(&fixture, rule, &next);
            let ok = if retry {
                let deadline = Instant::now() + TIME_LIMIT;
                let copy = interrupted_start(&fixture, &source, deadline);
                let mut granted = false;
                let result = recover(&copy, deadline, source.saved.as_ref(), || {
                    change();
                    granted = true;
                    Ok(())
                });
                assert!(granted, "{result:?}");
                assert_eq!(at(&copy).exists(), result.is_ok());
                result.is_ok()
            } else {
                change_during_permission(&fixture, source, change).is_ok()
            };
            if ok {
                published.push((rule, retry));
            }
        }
    }
    assert!(
        published.is_empty(),
        "published despite a rule change (rule, retry): {published:?}"
    );
}

#[test]
fn a_saved_delegate_rechecks_limits_edited_through_another_hard_link() {
    let mut published = Vec::new();
    for path in [".claude/settings.json", "scripts/guard.sh", ".claude/commands/check.md"] {
        let fixture = Fixture::repository();
        let hooks = r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"scripts/guard.sh"}]}]}}"#;
        put(&fixture.source, ".claude/settings.json", hooks);
        put(&fixture.source, "scripts/guard.sh", "old");
        put(&fixture.source, ".claude/commands/check.md", "old");
        let source = claude(&fixture, false);
        let result = change_during_permission(&fixture, source, || {
            edit_through_another_name(&fixture, path, b"new");
        });
        if result.is_ok() {
            published.push(path);
        }
    }
    assert!(published.is_empty(), "published despite a change to {published:?}");
}

#[test]
fn a_saved_delegate_rechecks_a_command_when_its_other_hard_link_is_removed() {
    for remove in ["before", "never", "during"] {
        let fixture = Fixture::repository();
        let source = claude(&fixture, false);
        let path = ".claude/commands/check.md";
        put(&fixture.source, path, "check");
        let alias = fixture.root.join("alias");
        fs::hard_link(fixture.source.join(path), &alias).unwrap();
        if remove == "before" {
            fs::remove_file(&alias).unwrap();
            let error = fixture.copy(&earlier(), source, |_| panic!("prepared")).unwrap_err();
            assert!(error.message().contains(path), "{error:?}");
            continue;
        }
        let result = change_during_permission(&fixture, source, || {
            if remove == "during" {
                fs::remove_file(&alias).unwrap();
            }
        });
        assert_eq!(result.is_ok(), remove == "never", "removed: {remove}");
    }
}

#[test]
fn a_saved_delegate_rechecks_the_empty_folder_its_parent_works_in() {
    for empty in [true, false] {
        let fixture = Fixture::repository();
        let sub = fixture.source.join("chapter");
        fs::create_dir(&sub).unwrap();
        if !empty {
            put(&sub, "page", "original");
        }
        let mut source = claude(&fixture, true);
        source.task.as_mut().unwrap().from = folder(&sub);
        let result = change_during_permission(&fixture, source, || {
            put(&sub, "new", "later");
        });
        assert_eq!(result.is_err(), empty, "empty at approval: {empty}");
    }
}

#[test]
fn a_saved_worktree_needs_its_main_checkout_to_stay_in_place_during_permission() {
    for replace in [false, true] {
        let mut fixture = Fixture::repository();
        fixture.commit("first");
        let main = fixture.source.clone();
        fixture.source = fixture.root.join("linked");
        git(
            &main,
            &["worktree", "add", "-q", "--detach", fixture.source.to_str().unwrap()],
        );
        put(&fixture.source, ".gitignore", "page\n");
        let source = recorded(&fixture, false);
        let result = change_during_permission(&fixture, source, || {
            fs::rename(&main, fixture.root.join("moved")).unwrap();
            if replace {
                fs::create_dir(&main).unwrap();
                git(&main, &["init", "-q", "-b", "main"]);
            }
        });
        assert!(result.is_err(), "published using the detached index");
    }
}

#[test]
fn a_saved_delegate_allows_unrelated_writes_while_waiting_for_permission() {
    for free in [true, false] {
        let fixture = Fixture::repository();
        let root = &fixture.source;
        put(root, ".gitignore", "server.log\n");
        put(root, "HEAD", "first");
        put(root, ".claude/settings.json", "{}");
        let source = claude(&fixture, free);
        let copy = change_during_permission(&fixture, source, || {
            put(root, "page", "later");
            put(root, "server.log", "more");
            put(root, "HEAD", "later");
            put(root, "new/output", "more");
            if free {
                put(root, ".claude/commands/optional.md", "more");
            }
        })
        .unwrap();
        assert_eq!(fs::read(at(&copy).join("page")).unwrap(), b"original");
        assert_eq!(fs::read(root.join("page")).unwrap(), b"later");
        assert!(!at(&copy).join("server.log").exists());
    }
}

#[test]
fn a_saved_copy_checks_rules_after_a_burst_of_unrelated_writes() {
    for restricted in [false, true] {
        let fixture = Fixture::new();
        let source = recorded(&fixture, false);
        let result = change_during_permission(&fixture, source, || {
            for i in 0..1152 {
                fs::write(fixture.source.join(format!("output-{i}")), "new").unwrap();
            }
            if restricted {
                put(&fixture.source, ".gitignore", "page\n");
            }
        });
        assert_eq!(result.is_err(), restricted, "restriction added: {restricted}");
    }
}

#[test]
fn a_saved_worktree_watches_its_own_index_and_the_common_exclusions() {
    for shared_rule in [false, true] {
        let mut fixture = Fixture::repository();
        fixture.commit("first");
        let main = fixture.source.clone();
        fixture.source = fixture.root.join("linked");
        git(
            &main,
            &["worktree", "add", "-q", "--detach", fixture.source.to_str().unwrap()],
        );
        put(&fixture.source, "draft", "saved");
        let source = recorded(&fixture, false);
        let result = change_during_permission(&fixture, source, || {
            if shared_rule {
                put(&main, ".git/info/exclude", "draft\n");
            } else {
                put(&main, ".git/index.lock", "");
                fs::remove_file(main.join(".git/index.lock")).unwrap();
            }
        });
        assert_eq!(result.is_err(), shared_rule, "{result:?}");
    }
}

fn interrupted_start(fixture: &Fixture, source: &CopySource, deadline: Instant) -> Box<ProjectCopy> {
    let mut saved = None;
    let result = make(
        &earlier(),
        source,
        &fixture.state,
        (&fixture.cancel, deadline),
        &OnceLock::new(),
        |prepared| {
            let copy = prepared.copy;
            crate::project::recovery::integration::remember(
                &fixture.state,
                &copy,
                &prepared_folder(&copy)?,
                prepared.paths,
            )?;
            saved = Some(copy);
            Ok(|| Ok(()))
        },
        |_| Err(rustix::io::Errno::IO),
    );
    assert_eq!(result.err(), Some(ProjectError::from(rustix::io::Errno::IO)));
    saved.unwrap()
}

#[test]
fn a_prepared_copy_can_be_reviewed_for_removal_until_publication_resumes() {
    use crate::project::recovery::integration::inspect_copies;

    for repository in [false, true] {
        let fixture = if repository {
            let fixture = Fixture::repository();
            fixture.commit("first");
            fixture
        } else {
            Fixture::new()
        };
        let source = recorded(&fixture, false);
        let deadline = Instant::now() + TIME_LIMIT;
        let copy = interrupted_start(&fixture, &source, deadline);
        let (keeper, _) = Keeper::start(&fixture.state).unwrap();
        let mut plan = super::removal::plan(&[&copy]);
        plan.review.target = crowbar_protocol::lever::ReviewCopies::Copy {
            project: copy.project.clone(),
            id: copy.id.clone(),
        };
        plan.prepared_only.insert(copy.id.clone());
        let manual = inspect_copies(Some(&keeper), &plan, &[]);
        assert_eq!(manual.review.copies[0].blocked, None);
        assert_eq!(manual.review.copies[0].work, CopyWork::Clean);
        assert!(plan.approved(&manual.seals).is_ok());
        recover(&copy, deadline, source.saved.as_ref(), || Ok(())).unwrap();
        let reserved = inspect_copies(Some(&keeper), &plan, &[]);
        assert!(reserved.review.copies[0].blocked.is_some());
        assert!(plan.approved(&reserved.seals).is_err());
        plan.prepared_only.clear();
        let published = inspect_copies(Some(&keeper), &plan, &[]);
        assert_eq!(published.review.copies[0].blocked, None);
        assert_eq!(published.review.copies[0].work, CopyWork::Clean);
        assert!(plan.approved(&published.seals).is_ok());
        assert_ne!(manual.seals, published.seals);
        assert_eq!(fs::read(at(&copy).join("page")).unwrap(), b"original");
    }
}

#[test]
fn a_saved_copy_rechecks_rules_at_the_last_deadline_check_before_rename() {
    let fixture = Fixture::new();
    let source = recorded(&fixture, false);
    let deadline = Instant::now() + TIME_LIMIT;
    let copy = interrupted_start(&fixture, &source, deadline);
    let granted = std::cell::Cell::new(false);
    let result = publish_recorded(
        &copy,
        deadline,
        source.saved.as_ref(),
        || {
            granted.set(true);
            Ok(())
        },
        || {
            if granted.get() {
                put(&fixture.source, ".gitignore", "page\n");
            }
            Instant::now()
        },
        rustix::fs::syncfs,
    );
    assert!(granted.get());
    assert!(!at(&copy).exists(), "published after the final rule change");
    assert!(result.unwrap_err().message().contains("changed"));
    assert_eq!(prepared_folder(&copy).unwrap().identity, copy.working.identity);
}

#[test]
fn a_recovery_retry_checks_access_after_the_flush_and_time_after_permission() {
    let fixture = Fixture::new();
    let source = recorded(&fixture, false);
    let deadline = Instant::now() + TIME_LIMIT;
    let copy = interrupted_start(&fixture, &source, deadline);
    let flushed = std::cell::Cell::new(false);
    let now = std::cell::Cell::new(Instant::now());
    let retry = publish_recorded(
        &copy,
        deadline,
        source.saved.as_ref(),
        || {
            assert!(flushed.get());
            now.set(deadline);
            Ok(())
        },
        || now.get(),
        |_| {
            flushed.set(true);
            Ok(())
        },
    );
    assert_eq!(now.get(), deadline);
    assert_eq!(retry, Err(failure(crate::project::FOLDER_TIMEOUT)));
    assert!(!Path::new(&copy.working.path).exists());
    assert_eq!(prepared_folder(&copy).unwrap().identity, copy.working.identity);
}

#[test]
fn a_saved_copy_checks_the_original_folder_again_at_publication() {
    let fixture = Fixture::new();
    let source = recorded(&fixture, false);
    let moved = fixture.root.join("moved");
    let result = fixture.copy(&earlier(), source, |_| {
        fs::rename(&fixture.source, &moved)?;
        fs::create_dir(&fixture.source)?;
        fs::write(fixture.source.join("page"), "replacement")?;
        Ok(())
    });
    assert!(result.unwrap_err().message().contains("replaced"));
    assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"replacement");
    assert_eq!(fs::read(moved.join("page")).unwrap(), b"original");
    assert_eq!(fs::read_dir(fixture.state.join("copies")).unwrap().count(), 0);
}
