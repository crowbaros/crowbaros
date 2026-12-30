use super::repository::{delegate, put};
use super::*;
use crate::project::Folder;
use crate::project::history::{Scope, TimeLimits, capture};
use crate::project::recovery::{Keeper, Start, copy::SavedStart};
use crowbar_protocol::lever::RecoveryStart;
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
    let mut source = if task {
        delegate(&fixture.source)
    } else {
        folder(&fixture.source).into()
    };
    let scope = Scope {
        cwd: source.project.path.clone(),
        folders: vec![Folder {
            path: source.project.path.clone(),
            identity: source.project.identity.clone(),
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
