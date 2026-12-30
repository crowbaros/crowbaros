use super::instructions::compose;
use super::*;
use crowbar_protocol::lever::{
    DefinitionChange, DefinitionContext, InstructionState, MAX_SESSION_INSTRUCTION_BYTES, SessionInstructions,
};
use git2::{Index, StatusOptions};
use proptest::prelude::*;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, symlink};
use std::path::PathBuf;

const STYLE: &str = "global/instructions/style.md";
const SKILL: &str = "global/skills/style/SKILL.md";
const CHECK: &str = "---\nname: style\ndescription: Review the headings.\n---\n\nCheck heading levels.\n";

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let home = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lever-home-{}", crate::sys::random_hex(8)));
        fs::create_dir(&home).unwrap();
        Self(home)
    }

    fn root(&self) -> PathBuf {
        self.0.join(DIRECTORY)
    }

    fn repo(&self) -> Repository {
        Repository::open(self.root()).unwrap()
    }

    fn request(&self, request: Request) -> Result<Answer> {
        run(&self.0, request)
    }

    fn save(&self, path: &str, expected: Option<&str>, text: &str) -> String {
        let Answer::Saved { revision, .. } = self.request(edit(path, expected, text)).unwrap() else {
            panic!()
        };
        revision
    }

    fn read(&self, path: &str, at: Option<&str>) -> String {
        let Answer::Read { text, .. } = self
            .request(Request::Read {
                path: key(path),
                at: at.map(str::to_owned),
            })
            .unwrap()
        else {
            panic!()
        };
        text
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn key(path: &str) -> DefinitionPath {
    DefinitionPath::try_from(path.to_owned()).unwrap()
}

fn edit(path: &str, expected: Option<&str>, text: &str) -> Request {
    Request::Edit {
        path: key(path),
        expected: expected.map(str::to_owned),
        text: text.to_owned(),
    }
}

fn recover(path: &str, expected: Option<&str>, revision: &str) -> Request {
    Request::Recover {
        path: key(path),
        expected: expected.map(str::to_owned),
        revision: revision.to_owned(),
    }
}

#[test]
fn each_definition_has_readable_history_and_recovery_is_a_new_commit() {
    let home = Home::new();
    assert_eq!(
        home.request(Request::List {}).unwrap(),
        Answer::List {
            revision: None,
            paths: vec![]
        }
    );
    assert!(
        home.request(Request::Read {
            path: key(STYLE),
            at: None
        })
        .is_err()
    );
    assert!(!home.root().exists());
    for (path, original) in [(STYLE, "  Use the person’s words.\r\n"), (SKILL, CHECK)] {
        let first = home.save(path, None, original);
        let file = home.root().join(path);
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(home.root().metadata().unwrap().mode() & 0o777, 0o700);
        let next = format!("{original}\nKeep the title short.\n");
        let second = home.save(path, Some(&first), &next);
        assert_eq!(home.save(path, Some(&second), &next), second);
        assert_eq!(home.read(path, Some(&first)), original);
        assert_eq!(home.read(path, None), next);
        assert!(home.request(edit(path, Some(&first), "stale")).is_err());
        let Answer::Saved { revision: removed, .. } = home
            .request(Request::Remove {
                path: key(path),
                expected: second.clone(),
            })
            .unwrap()
        else {
            panic!()
        };
        assert!(!file.exists());
        assert!(
            home.request(Request::Read {
                path: key(path),
                at: None
            })
            .is_err()
        );
        assert!(home.request(recover(path, None, &removed)).is_err());
        let Answer::Saved {
            revision: recovered, ..
        } = home.request(recover(path, None, &first)).unwrap()
        else {
            panic!()
        };
        assert_eq!(home.read(path, None), original);
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        let Answer::History { versions, before } = home
            .request(Request::History {
                path: key(path),
                before: None,
            })
            .unwrap()
        else {
            panic!()
        };
        assert!(before.is_none());
        assert_eq!(
            versions.into_iter().map(|v| (v.revision, v.change)).collect::<Vec<_>>(),
            [
                (recovered, DefinitionChange::Created),
                (removed, DefinitionChange::Removed),
                (second, DefinitionChange::Edited),
                (first, DefinitionChange::Created)
            ]
        );
        assert!(
            home.repo()
                .statuses(Some(StatusOptions::new().include_untracked(true)))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn only_an_unborn_branch_can_start_without_an_index() {
    let home = Home::new();
    fs::DirBuilder::new().mode(0o700).create(home.root()).unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main").unwrap().external_template(false);
    Repository::init_opts(home.root(), &options).unwrap();
    let index = home.root().join(".git/index");
    assert!(!index.exists());
    let first = home.save(STYLE, None, "Ready.");
    assert!(home.repo().statuses(None).unwrap().is_empty());
    fs::remove_file(&index).unwrap();
    assert_eq!(
        home.request(edit(SKILL, None, CHECK)).unwrap_err().code,
        ErrorCode::Refused
    );
    assert!(!index.exists());
    assert!(!home.root().join(SKILL).exists());
    assert_eq!(home.repo().head().unwrap().target().unwrap().to_string(), first);
}

#[test]
fn commits_keep_unrelated_staged_unstaged_and_untracked_work_out_of_every_revision() {
    let home = Home::new();
    let first = home.save(STYLE, None, "Start small.");
    home.save(SKILL, None, CHECK);
    let root = home.root();
    let local = "PRIVATE_ENV PRIVATE_FOLDER PRIVATE_TRUST PRIVATE_PERMISSION PRIVATE_THREAD";
    let repo = home.repo();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "PRIVATE_PERSON").unwrap();
    config.set_str("user.email", "private@example.org").unwrap();
    let mut index = repo.index().unwrap();
    fs::write(root.join(SKILL), "PRIVATE_STAGED").unwrap();
    fs::write(root.join(".env"), local).unwrap();
    index.add_path(Path::new(SKILL)).unwrap();
    index.add_path(Path::new(".env")).unwrap();
    index.write().unwrap();
    let staged = index.get_path(Path::new(SKILL), 0).unwrap().id;
    fs::write(root.join(SKILL), "PRIVATE_UNSTAGED").unwrap();
    fs::write(root.join("threads.db"), local).unwrap();
    fs::write(root.join("global/instructions/draft.md"), "PRIVATE_DRAFT").unwrap();
    let second = home.save(STYLE, Some(&first), "Keep the first paragraph short.");
    home.request(recover(STYLE, Some(&second), &first)).unwrap();
    assert_eq!(home.read(STYLE, None), "Start small.");
    assert_eq!(home.read(SKILL, None), CHECK);
    assert_eq!(fs::read_to_string(root.join(SKILL)).unwrap(), "PRIVATE_UNSTAGED");
    assert_eq!(fs::read_to_string(root.join("threads.db")).unwrap(), local);
    assert_eq!(
        fs::read_to_string(root.join("global/instructions/draft.md")).unwrap(),
        "PRIVATE_DRAFT"
    );
    let repo = home.repo();
    let index = repo.index().unwrap();
    assert_eq!(index.get_path(Path::new(SKILL), 0).unwrap().id, staged);
    assert!(index.get_path(Path::new(".env"), 0).is_some());
    let mut walk = repo.revwalk().unwrap();
    walk.push_head().unwrap();
    let mut count = 0;
    for id in walk {
        let commit = repo.find_commit(id.unwrap()).unwrap();
        assert_eq!(commit.author().email().unwrap(), "lever@example.org");
        assert_eq!(commit.committer().name().unwrap(), "Lever");
        assert!(!commit.message().unwrap().contains("PRIVATE"));
        let mut files = Index::new().unwrap();
        files.read_tree(&commit.tree().unwrap()).unwrap();
        for entry in files.iter() {
            let path = std::str::from_utf8(&entry.path).unwrap();
            assert!(matches!(path, STYLE | SKILL));
            let blob = repo.find_blob(entry.id).unwrap();
            let text = std::str::from_utf8(blob.content()).unwrap();
            assert!([CHECK, "Start small.", "Keep the first paragraph short."].contains(&text));
        }
        count += 1;
    }
    assert_eq!(count, 4);
}

#[test]
fn saving_one_definition_keeps_same_size_edits_to_other_files_visible_to_git() {
    let home = Home::new();
    let first = home.save(STYLE, None, "Start small.");
    home.save(SKILL, None, CHECK);
    let root = home.root();
    let repo = home.repo();
    let path = Path::new(SKILL);
    let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    fs::write(root.join(path), "cccc").unwrap();
    fs::File::open(root.join(path)).unwrap().set_modified(stamp).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(path).unwrap();
    let mut entry = index.get_path(path, 0).unwrap();
    let staged = repo.blob(b"bbbb").unwrap();
    entry.id = staged;
    index.add(&entry).unwrap();
    index.write().unwrap();
    fs::File::open(root.join(".git/index"))
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let status = || home.repo().status_file(path).unwrap();
    assert!(status().is_wt_modified());
    home.save(STYLE, Some(&first), "Check the example.");
    assert!(status().is_index_modified());
    assert!(status().is_wt_modified());
    assert_eq!(home.repo().index().unwrap().get_path(path, 0).unwrap().id, staged);
    assert_eq!(fs::read(root.join(path)).unwrap(), b"cccc");
}

#[test]
fn invalid_updates_and_dirty_targets_cannot_replace_a_persons_work() {
    let home = Home::new();
    for text in [
        "",
        "  ",
        "\0",
        "a\rb",
        "\u{1b}[2J",
        &"x".repeat(MAX_DEFINITION_BYTES + 1),
    ] {
        assert!(home.request(edit(STYLE, None, text)).is_err());
    }
    for text in [
        "body",
        &CHECK.replace("name: style", "name: test"),
        &CHECK.replace("description:", "allowed-tools:"),
        &CHECK.replace("Check heading levels.", ""),
    ] {
        assert_eq!(
            home.request(edit(SKILL, None, text)).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
    }
    assert!(!home.root().exists());
    let first = home.save(STYLE, None, "First.");
    let second = home.save(STYLE, Some(&first), "Second.");
    let file = home.root().join(STYLE);
    let remove = |revision: &str| Request::Remove {
        path: key(STYLE),
        expected: revision.to_owned(),
    };
    for request in [
        edit(STYLE, Some(&second), " "),
        edit(STYLE, None, "Accidental replacement"),
        remove(&first),
        recover(STYLE, Some(&first), &first),
        recover(STYLE, Some(&second), "HEAD~1"),
        recover(STYLE, Some(&second), &"f".repeat(40)),
        recover(SKILL, None, &first),
    ] {
        assert!(home.request(request).is_err());
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "Second.");
    fs::write(&file, "Hand edit").unwrap();
    let operations = [
        edit(STYLE, Some(&second), "Third."),
        remove(&second),
        recover(STYLE, Some(&second), &first),
    ];
    for request in &operations {
        assert!(home.request(request.clone()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "Hand edit");
    }
    let repo = home.repo();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(STYLE)).unwrap();
    index.write().unwrap();
    fs::write(&file, "Second.").unwrap();
    for request in operations {
        assert!(home.request(request).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "Second.");
    }
    assert_eq!(home.repo().head().unwrap().target().unwrap().to_string(), second);
}

#[test]
fn a_failed_branch_update_leaves_the_file_index_and_saved_revision_intact() {
    let home = Home::new();
    let first = home.save(STYLE, None, "Reviewed.");
    let repo = home.repo();
    let mut config = repo.config().unwrap();
    config.set_str("core.logallrefupdates", "not-a-boolean").unwrap();
    let index = home.root().join(".git/index");
    let original = fs::read(&index).unwrap();
    for request in [
        edit(STYLE, Some(&first), "Replacement."),
        edit(SKILL, None, CHECK),
        Request::Remove {
            path: key(STYLE),
            expected: first.clone(),
        },
    ] {
        assert!(home.request(request).is_err());
        assert_eq!(fs::read_to_string(home.root().join(STYLE)).unwrap(), "Reviewed.");
        assert!(!home.root().join(SKILL).exists());
        assert_eq!(fs::read(&index).unwrap(), original);
        assert_eq!(home.repo().head().unwrap().target().unwrap().to_string(), first);
    }
    config.set_bool("core.logallrefupdates", true).unwrap();
    home.save(STYLE, Some(&first), "Replacement.");
}

#[test]
fn links_and_git_locks_do_not_redirect_or_partially_publish_an_edit() {
    let home = Home::new();
    let guidance = home.0.join("AGENTS.md");
    fs::write(&guidance, "Repository rules.").unwrap();
    symlink(&home.0, home.root()).unwrap();
    assert!(home.request(edit(STYLE, None, "Unexpected")).is_err());
    fs::remove_file(home.root()).unwrap();
    let first = home.save(STYLE, None, "Saved.");
    let lock = home.root().join(".git/index.lock");
    fs::write(&lock, "Someone else's lock").unwrap();
    assert!(home.request(edit(STYLE, Some(&first), "Blocked")).is_err());
    assert_eq!(fs::read_to_string(&lock).unwrap(), "Someone else's lock");
    fs::remove_file(lock).unwrap();
    assert_eq!(fs::read_to_string(home.root().join(STYLE)).unwrap(), "Saved.");
    let file = home.root().join(STYLE);
    fs::remove_file(&file).unwrap();
    symlink(&guidance, &file).unwrap();
    assert!(home.request(edit(STYLE, Some(&first), "Blocked")).is_err());
    assert_eq!(fs::read_link(&file).unwrap(), guidance);
    symlink(&home.0, home.root().join("project")).unwrap();
    assert!(
        home.request(edit("project/p-a/instructions/rules.md", None, "Blocked"))
            .is_err()
    );
    assert!(!home.0.join("p-a").exists());
    assert_eq!(fs::read_to_string(guidance).unwrap(), "Repository rules.");
    assert_eq!(home.repo().head().unwrap().target().unwrap().to_string(), first);
}

#[test]
fn project_choices_have_history_without_becoming_instructions() {
    let home = Home::new();
    let path = "project/book/project.json";
    let initial = r#"{"name":"Book","icon":"pencil","pinned":false}"#;
    let invalid = r#"{"name":"Book","icon":"pencil","pinned":false,"mode":"full-access"}"#;
    assert!(home.request(edit(path, None, invalid)).is_err());
    assert!(!home.root().exists());
    let first = home.save(path, None, initial);
    let next = initial.replace("false", "true");
    let second = home.save(path, Some(&first), &next);
    assert!(home.request(edit(path, Some(&second), invalid)).is_err());
    assert!(home.request(edit(path, Some(&first), initial)).is_err());
    assert_eq!(home.read(path, None), next);
    assert_eq!(home.read(path, Some(&first)), initial);
    let context = DefinitionContext {
        project: Some("book".into()),
        ..Default::default()
    };
    let choices = instructions(&home.0, &context).unwrap();
    assert_eq!(choices.summary.revision.as_ref(), Some(&second));
    assert!(choices.text.is_none() && choices.summary.sources.is_empty());
    let instruction = "project/book/instructions/project.md";
    home.save(instruction, None, "Use short headings.");
    let chosen = instructions(&home.0, &context).unwrap();
    assert_eq!(chosen.summary.sources.len(), 1);
    assert_eq!(chosen.summary.sources[0].path, key(instruction));
    let text = chosen.text.unwrap();
    assert!(text.contains("Use short headings."));
    assert!(!text.contains("pinned"));
    home.request(recover(path, Some(&second), &first)).unwrap();
    assert_eq!(home.read(path, None), initial);
}

#[test]
fn a_context_keeps_other_projects_and_instances_out_and_kinds_separate() {
    let home = Home::new();
    home.save(STYLE, None, "Default.");
    home.save(SKILL, None, CHECK);
    home.save("machine/desk/instructions/style.md", None, "Here.");
    home.save("harness/one/instructions/style.md", None, "For one.");
    home.save("project/p-a/instructions/style.md", None, "For A.");
    home.save("project/p-b/instructions/book.md", None, "For B.");
    for (harness, project, expected) in [
        ("one", "p-a", "project/p-a/instructions/style.md"),
        ("two", "p-a", "project/p-a/instructions/style.md"),
        ("one", "p-b", "harness/one/instructions/style.md"),
        ("two", "p-b", "machine/desk/instructions/style.md"),
    ] {
        let context = DefinitionContext {
            machine: Some("desk".into()),
            harness: Some(harness.into()),
            project: Some(project.into()),
        };
        let Answer::Resolved { definitions, .. } = home.request(Request::Resolve { context }).unwrap() else {
            panic!()
        };
        let selected: Vec<_> = definitions.iter().map(|d| d.selected.to_string()).collect();
        assert!(selected.contains(&SKILL.to_owned()));
        assert!(selected.contains(&expected.to_owned()));
        assert_eq!(
            selected.contains(&"project/p-b/instructions/book.md".to_owned()),
            project == "p-b"
        );
        assert_eq!(selected.len(), if project == "p-b" { 3 } else { 2 });
    }
}

#[test]
fn a_full_home_can_resolve_every_source_and_replace_but_not_add_a_definition() {
    let home = Home::new();
    let first = home.save(STYLE, None, "Start small.");
    let repo = home.repo();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let author = parent.author();
    let mut update = git2::build::TreeUpdateBuilder::new();
    let id = repo.blob(b"Check the examples.").unwrap();
    for n in 1..MAX_DEFINITIONS {
        update
            .upsert(format!("global/instructions/item-{n}.md"), id, git2::FileMode::Blob)
            .unwrap();
    }
    let tree = repo
        .find_tree(update.create_updated(&repo, &parent.tree().unwrap()).unwrap())
        .unwrap();
    repo.commit(Some("HEAD"), &author, &author, "More instructions", &tree, &[&parent])
        .unwrap();
    let Answer::Resolved { definitions, .. } = home
        .request(Request::Resolve {
            context: DefinitionContext::default(),
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(definitions.len(), MAX_DEFINITIONS);
    assert!(home.request(edit(SKILL, None, CHECK)).is_err());
    assert!(!home.root().join(SKILL).exists());
    home.save(STYLE, Some(&first), "Read first.");
    assert_eq!(home.read(STYLE, None), "Read first.");
}

#[test]
fn a_manually_committed_invalid_skill_is_never_selected_or_recovered() {
    let home = Home::new();
    let path = "project/p-a/skills/style/SKILL.md";
    let good = home.save(path, None, CHECK);
    let repo = home.repo();
    let mut index = repo.index().unwrap();
    let malformed = CHECK.replace("---\n\n", "allowed-tools: all\n---\n\n");
    let oversized = vec![b'x'; MAX_DEFINITION_BYTES + 1];
    let at_limit = vec![b'z'; 1024 * 1024];
    for invalid in [malformed.as_bytes(), &[0xff], oversized.as_slice(), at_limit.as_slice()] {
        fs::write(home.root().join(path), invalid).unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
        let parent = repo.head().unwrap().peel_to_commit().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = parent.author();
        let bad = repo
            .commit(Some("HEAD"), &author, &author, "Manual edit", &tree, &[&parent])
            .unwrap()
            .to_string();
        let resolve = |id: &str| {
            home.request(Request::Resolve {
                context: DefinitionContext {
                    project: Some(id.into()),
                    ..Default::default()
                },
            })
        };
        assert!(resolve("p-b").is_ok());
        let error = resolve("p-a").unwrap_err();
        assert!(error.message.contains(path));
        assert_eq!(error.code, ErrorCode::Refused);
        for request in [
            Request::Read {
                path: key(path),
                at: None,
            },
            recover(path, Some(&bad), &bad),
        ] {
            assert_eq!(home.request(request).unwrap_err().code, ErrorCode::Refused);
        }
        assert_eq!(fs::read(home.root().join(path)).unwrap(), invalid);
        let local = vec![b'y'; invalid.len()];
        fs::write(home.root().join(path), &local).unwrap();
        assert_eq!(
            home.request(recover(path, Some(&bad), &good)).unwrap_err().code,
            ErrorCode::Refused
        );
        assert_eq!(fs::read(home.root().join(path)).unwrap(), local);
        fs::write(home.root().join(path), invalid).unwrap();
        home.request(recover(path, Some(&bad), &good)).unwrap();
        assert!(resolve("p-a").is_ok());
        assert_eq!(home.read(path, None), CHECK);
    }
    let current = home.repo().head().unwrap().target().unwrap().to_string();
    let large = vec![b'z'; 1024 * 1024 + 1];
    fs::write(home.root().join(path), &large).unwrap();
    let err = home.request(recover(path, Some(&current), &good)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    assert!(err.message.contains("1 MiB"));
    assert_eq!(fs::read(home.root().join(path)).unwrap(), large);
}

#[test]
fn history_can_continue_across_a_page_of_unrelated_commits() {
    let home = Home::new();
    let first = home.save(STYLE, None, "Original.");
    let repo = home.repo();
    let mut previous = repo.head().unwrap().peel_to_commit().unwrap();
    let tree = previous.tree().unwrap();
    let author = git2::Signature::now("Lever", "lever@example.org").unwrap();
    let unreferenced = repo
        .commit(None, &author, &author, "Outside history", &tree, &[])
        .unwrap();
    for _ in 0..256 {
        let next = repo
            .commit(Some("HEAD"), &author, &author, "Other work", &tree, &[&previous])
            .unwrap();
        previous = repo.find_commit(next).unwrap();
    }
    let page = |before| {
        let Answer::History { versions, before } = home
            .request(Request::History {
                path: key(STYLE),
                before,
            })
            .unwrap()
        else {
            panic!()
        };
        (versions, before)
    };
    let (versions, before) = page(None);
    assert!(versions.is_empty());
    assert!(before.is_some());
    let (versions, before) = page(before);
    assert!(before.is_none());
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].revision, first);
    assert!(
        home.request(recover(STYLE, Some(&first), &unreferenced.to_string()))
            .is_err()
    );
    assert_eq!(home.read(STYLE, None), "Original.");
}

fn everywhere() -> DefinitionContext {
    DefinitionContext {
        machine: Some("desk".into()),
        harness: Some("one".into()),
        project: Some("p-a".into()),
    }
}

#[test]
fn a_session_reads_only_the_saved_instructions_and_skills_of_its_own_scopes() {
    let home = Home::new();
    let read = || instructions(&home.0, &everywhere());
    assert!(is_empty(&home.0));
    assert_eq!(read().unwrap(), Instructions::default());
    assert!(is_empty(&home.0));
    home.save(SKILL, None, CHECK);
    let skills_only = read().unwrap();
    assert!(!is_empty(&home.0));
    assert!(skills_only.text.as_ref().unwrap().contains("Review the headings."));
    assert!(!skills_only.text.as_ref().unwrap().contains("Check heading levels."));
    assert_eq!(skills_only.skills["style"].read(&home.0).unwrap(), CHECK);
    assert_eq!(skills_only.summary.sources.len(), 1);
    assert_eq!(skills_only.summary.sources[0].path, key(SKILL));
    let revision = home.save("project/p-b/instructions/style.md", None, "Another project.");
    assert_eq!(
        read().unwrap().summary,
        SessionInstructions {
            revision: Some(revision),
            sources: skills_only.summary.sources.clone(),
            ..Default::default()
        }
    );
    assert_eq!(read().unwrap().digest(), skills_only.digest());
    let first = home.save("harness/one/instructions/style.md", None, "Saved.");
    fs::write(home.root().join("harness/one/instructions/style.md"), "Unsaved.").unwrap();
    let given = read().unwrap();
    assert!(
        given
            .text
            .unwrap()
            .contains("\n\n## harness/one/instructions/style.md\n\nSaved.")
    );
    assert_eq!(given.summary.revision, Some(first));
}

#[test]
fn a_file_that_is_not_a_valid_definition_is_named_and_an_invalid_skill_holds_nothing_back() {
    let home = Home::new();
    home.save(STYLE, None, "Saved.");
    let commit = |path: &str, bytes: &[u8]| {
        let repo = home.repo();
        let file = home.root().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repo.head().unwrap().peel_to_commit().unwrap();
        let author = parent.author();
        repo.commit(Some("HEAD"), &author, &author, "Manual edit", &tree, &[&parent])
            .unwrap();
    };
    home.save(SKILL, None, CHECK);
    let broken = "project/p-a/skills/style/SKILL.md";
    commit(broken, b"No header.");
    let given = instructions(&home.0, &everywhere()).unwrap();
    assert!(given.text.as_deref().unwrap().ends_with("Saved."));
    assert!(given.skills.is_empty());
    let state = |given: &Instructions, path| {
        given
            .summary
            .sources
            .iter()
            .find(|s| s.path == key(path))
            .unwrap()
            .state
    };
    assert_eq!(state(&given, broken), InstructionState::Invalid);
    assert_eq!(state(&given, SKILL), InstructionState::Replaced);
    commit(broken, CHECK.as_bytes());
    commit(SKILL, b"No header.");
    let given = instructions(&home.0, &everywhere()).unwrap();
    assert_eq!(given.skills["style"].read(&home.0).unwrap(), CHECK);
    assert_eq!(state(&given, broken), InstructionState::Applies);
    assert_eq!(state(&given, SKILL), InstructionState::Invalid);
    commit("project/p-a/instructions/book.md", &[0xff]);
    let error = instructions(&home.0, &everywhere()).unwrap_err();
    assert!(
        error.message.starts_with("Check project/p-a/instructions/book.md."),
        "{}",
        error.message
    );
}

proptest! {
    #[test]
    fn every_instruction_is_given_whole_from_general_to_specific_or_named_as_left_out(
        files in prop::collection::btree_map(
            (prop::sample::select(vec!["global", "machine/desk", "harness/one", "project/p-a"]), "[a-z]{1,3}|[a-z]{64}"),
            (prop::sample::select(vec![0_usize, 1, 20_000, 60_000, MAX_DEFINITION_BYTES - 40]), "[ -~]{1,40}"),
            0..30,
        ),
    ) {
        let files: Vec<_> = files
            .into_iter()
            .map(|((scope, name), (padding, words))| {
                (key(&format!("{scope}/instructions/{name}.md")), words + &"x".repeat(padding))
            })
            .collect();
        let given = compose(files.clone());
        let Some(text) = given.text else {
            prop_assert!(files.is_empty());
            return Ok(());
        };
        let mut ordered = files.clone();
        ordered.sort_by(|(a, _), (b, _)| (a.scope(), a.name()).cmp(&(b.scope(), b.name())));
        let paths: Vec<_> = ordered.iter().map(|(path, _)| path).collect();
        prop_assert_eq!(given.summary.sources.iter().map(|source| &source.path).collect::<Vec<_>>(), paths);
        prop_assert!(text.len() <= MAX_SESSION_INSTRUCTION_BYTES, "{}", text.len());
        let (mut position, mut unnamed) = (0, 0);
        for ((path, words), source) in ordered.iter().zip(&given.summary.sources) {
            let section = format!("\n\n## {path}\n\n{words}");
            if source.state == InstructionState::Applies {
                let found = text[position..].find(&section);
                prop_assert!(found.is_some(), "{} is missing or out of order", path);
                position += found.unwrap() + section.len();
            } else {
                prop_assert_eq!(source.state, InstructionState::TooLong);
                prop_assert!(!text.contains(&section));
                unnamed += usize::from(!text.lines().nth(2).unwrap().contains(&path.to_string()));
                prop_assert!(text.len() + section.len() > MAX_SESSION_INSTRUCTION_BYTES - 1024);
            }
        }
        prop_assert_eq!(unnamed > 0, text.lines().nth(2).unwrap().ends_with(&format!(" and {unnamed} more")));
        prop_assert_eq!(given.summary.sources.last().unwrap().state, InstructionState::Applies);
    }
}

#[test]
fn roles_are_separate_from_instructions_and_skills_and_keep_local_edits() {
    let home = Home::new();
    let role = "global/roles/style.md";
    let saved = home.save(role, None, "Review references.");
    home.save(STYLE, None, "Keep the headings.");
    home.save(SKILL, None, CHECK);
    let Answer::Resolved { definitions, .. } = home
        .request(Request::Resolve {
            context: DefinitionContext::default(),
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(definitions.len(), 3);
    let text = instructions(&home.0, &DefinitionContext::default())
        .unwrap()
        .text
        .unwrap();
    assert!(!text.contains("Review references."));
    assert_eq!(home.read(role, Some(&saved)), "Review references.");
    assert!(home.request(edit(role, None, "Replace.")).is_err());
    assert!(
        home.request(edit(role, Some(&saved), "Requires: root\nInspect."))
            .is_err()
    );
    assert!(
        home.request(edit(role, Some(&saved), "Authorization: Bearer example"))
            .is_err()
    );
    fs::write(home.root().join(role), "In progress.").unwrap();
    assert!(home.request(edit(role, Some(&saved), "Replace.")).is_err());
    assert_eq!(fs::read_to_string(home.root().join(role)).unwrap(), "In progress.");
    assert_eq!(home.read(SKILL, None), CHECK);
}

#[test]
fn a_role_follows_its_receiving_harness_and_project_without_loading_other_instructions() {
    let home = Home::new();
    for scope in ["global", "machine/desk", "harness/one", "project/p-a", "project/p-b"] {
        home.save(&format!("{scope}/roles/reviewer.md"), None, scope);
    }
    home.save("global/instructions/reviewer.md", None, "Separate guidance.");
    let mut context = everywhere();
    for expected in ["project/p-a", "harness/one", "machine/desk", "global"] {
        let role = RoleRead {
            context: context.clone(),
            name: "reviewer".into(),
        };
        let discovery = Roster::read(Some(&home.0), None).unwrap();
        assert!(discovery.resolve(&role).is_err());
        let roster = Roster::read(Some(&home.0), Some(std::slice::from_ref(&role))).unwrap();
        let (offer, text) = roster.resolve(&role).unwrap();
        assert_eq!(text, expected);
        assert_eq!(offer.source_label(), format!("{expected}/roles/reviewer.md"));
        let source = offer.source.unwrap();
        assert!(
            source
                .shadowed
                .iter()
                .all(|other| other.conflict && other.path.kind() == DefinitionKind::Role)
        );
        match expected {
            "project/p-a" => context.project = None,
            "harness/one" => context.harness = None,
            _ => context.machine = None,
        }
    }
}

#[test]
fn selected_roles_use_one_revision_and_a_bad_override_does_not_reveal_the_example() {
    let home = Home::new();
    let path = "global/roles/reviewer.md";
    let revision = home.save(path, None, "One.");
    let role = RoleRead {
        context: everywhere(),
        name: "reviewer".into(),
    };
    let read = || Roster::read(Some(&home.0), Some(std::slice::from_ref(&role))).unwrap();
    let roster = read();
    home.save(path, Some(&revision), "Two.");
    assert_eq!(roster.resolve(&role).unwrap().1, "One.");
    assert_eq!(read().resolve(&role).unwrap().1, "Two.");
    let repo = home.repo();
    fs::write(home.root().join(path), "Requires: unsupported\n\nThree.").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let author = parent.author();
    repo.commit(Some("HEAD"), &author, &author, "Manual edit", &tree, &[&parent])
        .unwrap();
    let roster = read();
    assert!(roster.resolve(&role).unwrap_err().message.contains(path));
    assert!(
        roster
            .offers(&role.context)
            .unwrap()
            .iter()
            .any(|item| item.name == "reviewer" && item.problem.is_some())
    );
}

#[test]
fn role_prose_allows_discussing_bearer_tokens_and_citing_a_commit() {
    let path = "global/roles/reviewer.md";
    let instructions = [
        "Check that bearer tokens never reach a log.",
        "Check bearer auth before release.",
        "Check bearer token expiry in 2026.",
        "Compare https://example.org/@reviewer with the earlier report.",
        "Explain the bearer header and bearer scheme.",
        "Compare https://example.org/commit/1234567890abcdef1234567890abcdef12345678.",
        "Compare the changes with commit 1234567890abcdef1234567890abcdef12345678.",
    ];
    let errors = instructions.map(|text| Home::new().request(edit(path, None, text)).err());
    assert!(errors.iter().all(Option::is_none), "{errors:?}");
    for text in [
        "Use Bearer example123token456.",
        "Use Bearer token-123.",
        "Use Bearer token_123.",
        "Use Bearer token.123.",
        "Authorization: Bearer abcdefghijklmnop",
        "Authorization:  Bearer\texample",
        "Use bearer token abcdefghijklmnopqrstuvwxyz.",
        "Use bearer token-123.",
        "Use https://example@example.org/",
        "Use sk-example.",
        "Use 123456789012345678901234567890xyz.",
        "token=1234567890abcdef1234567890abcdef12345678",
        "Bearer 1234567890abcdef1234567890abcdef12345678",
    ] {
        assert!(Home::new().request(edit(path, None, text)).is_err());
    }
}

#[test]
fn a_bearer_value_or_url_password_cannot_use_the_commit_exception() {
    let path = "global/roles/reviewer.md";
    let refused = [
        "Use bearer token example123token456.",
        "Use bearer tokens abcdef0123.",
        "Use https://user:1234567890abcdef1234567890abcdef12345678@example.org/private.",
        "Use https://user:short@example.org/private.",
    ]
    .map(|text| Home::new().request(edit(path, None, text)).is_err());
    assert_eq!(refused, [true; 4]);
}

#[test]
fn role_prose_never_saves_labeled_credentials_as_instructions() {
    let path = "global/roles/reviewer.md";
    for prose in [
        "Explain Basic authentication to the reviewer.",
        "Check why the password field is required.",
        "Review notes about tokens, expiry dates and key=value syntax.",
        "Check whether token == expected after a refresh.",
    ] {
        Home::new().request(edit(path, None, prose)).unwrap();
    }
    let refused = [
        "Authorization: Basic ZXhhbXBsZTpleGFtcGxl",
        "Use the header Authorization:  Basic\tZXhhbXBsZTpleGFtcGxl.",
        "Use `password=example123` for this check.",
        "Set API_KEY=example123 for this check.",
        "Visit https://example.org/?token=example123.",
    ]
    .map(|text| {
        Home::new()
            .request(edit(path, None, text))
            .is_err_and(|error| error.message.contains("credentials"))
    });
    assert_eq!(refused, [true; 5]);
}

#[test]
fn role_instructions_can_discuss_authorization_and_token_limits() {
    let path = "global/roles/reviewer.md";
    for text in [
        "Flag calls with max_tokens=4096.",
        "Check authorization, basic input handling and errors.",
        "Check these headers: Content-Security-Policy and Content-Type.",
        "Check the header: Content-Security-Policy must block inline scripts.",
        "Check --max-tokens=4096, token_limit=1000 and max_output_tokens: 512.",
        "Reject requests without a bearer token.\n\n## 2. Report findings",
        "Reject requests without a bearer token.\n\nResponsibilities:",
        "Check the design tokens: apps/shell/src/theme.rs",
        "Check the password: lever/src/service/auth.rs",
        "Check authorization: return 401 for missing sessions.",
        "Reject requests without a bearer token.\n    Responsibilities:",
        "Verify each bearer token\n\n    2. Check expiry.",
        "Verify each bearer token\n## 2. Report findings",
        "Check the password: reject empty values.",
        "Check authorization: reject requests without a valid session.",
        "Check authorization: deny anonymous requests.",
        "Check authorization: reject missing sessions.",
        "Check authorization: lever/src/service",
        "Check the api_key: read it from the keyring.",
        "Check authorization: see #1067 for the rules.",
        "- **Authorization:** see #1067 for the rules.",
        "Authorization: see #1067 for the rules.",
        "Check `require_authorization: false` on public routes.",
        "Ensure `authorization: required` is set on admin routes.",
        "Reject `skip_authorization: true` outside health checks.",
        "Use `check_authorization: fn(&Request)` in handlers.",
        "Check each bearer token:\n\nResponsibilities:",
        "Check each bearer token:\n\n401 responses must not include stack traces.",
        "Review requests with a bearer token:\n\nOAuth2 scopes must match the route.",
        "Check the bearer token:\n\nlever/src/service/auth.rs enforces expiry.",
        "Check each bearer token:\n```\n```\nResponsibilities:",
        "Check each bearer token:\n```\n```\nResponsibilities",
        "Check each bearer token:\n\nResponsibilities",
        "Reject requests without an `Authorization:` header.",
        "- `Authorization:` confirm each route checks the caller.",
        "`Authorization: none` must be rejected.",
        "Check the bearer token:\n```\npython3 -m pytest tests/auth\n```",
        "Validate the bearer token:\n```\nauthenticate_session(token)\n```",
        "Rules for each bearer token:\n\n401 responses must not name the account.",
        "Rules for each bearer token:\n\nResponsibilities:",
        "- **Authorization:** return 401.",
        "Check authorization: basic auth must be disabled.",
        "- **Authorization:** token checks must verify expiry.",
        "Check the api_key: `None` must be rejected.",
        "**Password:** `null` must be rejected.",
        "Token: see #1067 for the expiry rules.",
        "- **Password:** see #1067 for the rules.",
        "- **Authorization:** return 401 for missing sessions.",
        "Check authorization: token expiry must be verified.",
        "Check authorization: basic authentication is disabled.",
        "Check authorization: bearer tokens should expire.",
        "- **Authorization:** confirm each route checks the caller.",
        "Password: reject empty values.",
        "Token: check expiry.",
        "On each pass:\n    1. Read the diff.",
        "Check these tokens:\n    1. Expiry",
        "Review authorization:\n    - Confirm each route checks the caller.",
        "On each pass:\n1. Read the diff.",
        "Check these tokens:\n1. Expiry",
        "Check authorization: lever/src/service/requests.rs",
        "Keep budget_tokens: 10000",
        "Use max_completion_tokens=4096.",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(result.is_ok(), "{text:?}: {:?}", result.err());
    }
}

#[test]
fn role_instructions_can_describe_validation_without_setting_header_values() {
    let path = "global/roles/reviewer.md";
    for text in [
        "Keep it basic. Only report bugs that break a build.",
        "Keep comments basic. Open the diff before you comment.",
        "Check basic OpenAPI validation.",
        "## Basic Overview",
        "## Basic Options",
        "Check basic OpenCode configuration.",
        "Check basic OpenAPI routes.",
        "Reject HTTP Basic. Only allow bearer tokens.",
        "Disable HTTP Basic. Open an issue if any endpoint accepts it.",
        "Keep checks basic.\nOmit style nits.",
        "Check basic (Optional) fields.",
        "## Basic\n\nOnly read the diff.",
        "Check `password: null` is rejected.",
        "Check `token: string` in the interface.",
        "Confirm `secret: true` marks the field.",
        "Set \"token: none\" for guests.",
        "Check the bearer token\n\n    tests/auth/session_expiry.rs",
        "Explain bearer\n\n    authenticate_session",
        "Explain bearer:\n```\nauthenticate_session\n```",
        "Check the bearer token:\n```\ntests/auth/session_expiry.rs\n```",
        "Check `\"Authorization:\"` header handling.",
        "Check HTTP Basic Only when the service permits it.",
        "Check authorization: basic OpenAPI checks must pass.",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(result.is_ok(), "{text:?}: {:?}", result.err());
    }
}

#[test]
fn role_validation_rejects_credentials_in_inline_commands_and_prose() {
    let path = "global/roles/reviewer.md";
    for text in [
        "Run `curl -H \"Authorization: Bearer opensesame\" https://example.org` to test.",
        "Run `curl -H \"Authorization: Token opensesame\" https://example.org` to test.",
        "Run `curl -H 'Authorization: Bearer opensesame' https://example.org` to test.",
        "Run `curl -H 'Proxy-Authorization: token opensesame' https://example.org`.",
        "Send `password: opensesame` to the service.",
        "Send Authorization:Basic YTpi with each request.",
        "Send Proxy-Authorization: bAsIc OnBhc3M= with each request.",
        "Use Basic dXNlcjpwYXNz for this check.",
        "Send `Basic YTpi` with each request.",
        "Use BeArEr ToKeN\n```\nabcdefghijklmnop\n```",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(result.is_err_and(|err| err.message.contains("credentials")), "{text:?}");
    }
}

#[test]
fn role_examples_can_refer_to_parameters_and_types() {
    let path = "global/roles/reviewer.md";
    for text in [
        "Run `curl -H \"Authorization: Bearer $TOKEN\" https://example.org` to test.",
        "Run `curl -H \"Authorization: Bearer ${TOKEN}\" https://example.org` to test.",
        "Run `curl -H \"Authorization: Bearer <token>\" https://example.org` to test.",
        "Run `curl -H \"Authorization: token $GH\" https://example.org` to test.",
        "curl -H \"Authorization: Bearer $TOKEN\" https://example.org",
        "```sh\ncurl -H \"Authorization: Bearer $TOKEN\" https://example.org\n```",
        "Review `fn login(token: &str)` first.",
        "Check `token: str` in the interface.",
        "Check `password: undefined` is rejected.",
        "Check `password: required` in the schema.",
        "Check `secret: bool` in the schema.",
        "Check `token: number` in the interface.",
        "Check `password: optional` in the schema.",
        "Check `password: empty` is rejected.",
        "Check `token: Option<String>` in the schema.",
        "Check `token: int` in the interface.",
        "Use `Authorization: Bearer $REVIEW_TOKEN_2026`.",
        "Use `Authorization: Bearer ${REVIEW_SERVICE_TOKEN}`.",
        "Run `curl -H \"Authorization: Bearer <your-token>\" https://example.org` to test.",
        "Run `curl -H \"Authorization: Bearer <access-token>\" https://example.org` to test.",
        "Run `curl -H \"X-API-Key: <api-key>\" https://example.org` to test.",
        "Keep checks basic. #1506 covers the rest.",
        "Keep the checks basic; #1786 covers the rest.",
        "## Basic\n\n1486 lines at most.",
        "Keep checks basic (#1506).",
        "```rust\nstruct Login {\n    token: String,\n}\n```",
        "```ts\npassword: string;\n```",
        "```yaml\npassword: null\n```",
        "Check `api_key: string` in the schema.",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(result.is_ok(), "{text:?}: {:?}", result.err());
    }
}

#[test]
fn typed_fields_in_role_examples_distinguish_empty_defaults_from_literal_credentials() {
    let path = "global/roles/reviewer.md";
    for text in [
        r#"token: string = """#,
        "token: str = None",
        r#"let api_key: Option<SecretString> = Some("");"#,
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(result.is_ok(), "{text:?}: {:?}", result.err());
    }
    for text in [
        r#"let api_key: Option<SecretString> = Some("opensesame");"#,
        r#"const password: string = "hunter2";"#,
        r#"TOKEN: Option<&str> = Some("test-token")"#,
        "const password: string='example';",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(result.is_err_and(|err| err.message.contains("credentials")), "{text:?}");
    }
}

#[test]
fn roles_cannot_embed_credentials_in_code_examples() {
    let path = "global/roles/reviewer.md";
    for text in [
        "Send the header (Basic dXNlcjpwYXNz) with each request.",
        "client.auth(\"Basic dXNlcjpwYXNz\")",
        "[\"Basic dXNlcjpwYXNz\"]",
        "Use Basic: dXNlcjpwYXNz for this check.",
        "header=Basic dXNlcjpwYXNz",
        "Use Basic:\n```\ndXNlcjpwYXNz\n```",
        "Use Basic:\n```text\ndXNlcjpwYXNz\n```",
        "Use `Authorization: Bearer ${TOKEN}suffix`.",
        "Use `Authorization: Bearer <token>-suffix`.",
        "Use `password: <token>suffix`.",
        "Use `password: ex<ample>123`.",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(
            result.is_err_and(|error| error.message.contains("credentials")),
            "{text:?}"
        );
    }
}

#[test]
fn a_role_cannot_save_headers_or_quoted_credentials() {
    let path = "global/roles/reviewer.md";
    for text in [
        "password: example123",
        "X-API-Key: example123",
        "Send `X-API-Key: opensesame` with each request.",
        "X-API-Key: opensesame # staging",
        "X-API-Key: opensesame",
        "API_KEY: opensesame",
        "Authorization: Token example123",
        "Authorization: ApiKey example123",
        "Proxy-Authorization: Custom example",
        "Authorization: Custom example123",
        "Use password: example/123.abc",
        "Password:\n    example123",
        "Use Bearer\n    example123token456",
        "Use Bearer\nexample123token456",
        "Authorization: Custom 401",
        "Use Bearer\n```\nexample123token456\n```",
        "Use Bearer\n\n    example123token456",
        "Authorization: Custom #1067",
        "Authorization: Token #1067",
        "Check authorization: see #1067abc for the rules.",
        "Send `Authorization: Custom example123` to the service.",
        "curl -H \"Authorization: Basic dXNlcjpwYXNz\" https://example.org",
        "curl -H \"Authorization: Token opensesame\" https://example.org",
        "curl -H \"Authorization: Bearer opensesame\" https://example.org",
        "```sh\ncurl -H \"Authorization: Bearer opensesame\" https://example.org\n```",
        "Send Authorization: Basic dXNlcjpwYXNz with each request.",
        "curl -H 'Authorization: Token opensesame' https://example.org",
        "Send Authorization: Basic YTpi with each request.",
        "Send this bearer token:\n```\nexample123token456\n```",
        "Send this bearer token:\n\n    example123token456",
        "Send this bearer token:\n```text\n1234567890abcdef1234567890abcdef12345678\n```",
        "Use this bearer:\n~~~text\nexample123token456\n~~~",
        "Read these bearer tokens:\n\n    example123token456",
        "Send `Authorization: Token opensesame` to the service.",
        "Password:\n    opensesame",
        "**Password:**\n    example123",
        "Authorization:\n    ApiKey example123",
        "X-API-Key:\n    opensesame",
        "Authorization: Bearer\n    example",
        "Use bearer token\n    example123token456",
        "**Password:** example123",
        "`X-API-Key`: example123",
        "__Password:__ example123",
        r#"{"password":"example123"}"#,
        "Use the header value Bearer abcdefghijklmnop",
        "'client_secret': 'example123'",
        "authorization = token example123",
    ] {
        let result = Home::new().request(edit(path, None, text));
        assert!(
            result.is_err_and(|error| error.message.contains("credentials")),
            "{text:?}"
        );
    }
}

proptest! {
    #[test]
    fn authorization_examples_distinguish_complete_references_from_literal_headers(
        tail in "[A-Z0-9_]{1,32}",
        quote in prop::sample::select(vec!["'", "\""]),
        scheme in prop::sample::select(vec!["Bearer", "Token"]),
    ) {
        let path = key("global/roles/reviewer.md");
        let command = |value: &str| {
            format!("Run `curl -H {quote}Authorization: {scheme} {value}{quote} https://example.org`.")
        };
        let name = format!("ROLE_{tail}");
        for variable in [format!("${name}"), format!("${{{name}}}"), format!("<{name}>"), format!("<role-{tail}>")] {
            prop_assert!(validate(&path, &command(&variable)).is_ok());
            let literal = command(&format!("{variable}-suffix"));
            prop_assert!(validate(&path, &literal).is_err_and(|err| err.message.contains("credentials")));
        }
    }

    #[test]
    fn role_validation_recognizes_basic_values_in_their_original_case(
        name in "[a-zA-Z]{1,8}",
        quote in prop::sample::select(vec!["", "'", "\"", "`"]),
    ) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let path = key("global/roles/reviewer.md");
        let encoded = STANDARD.encode(format!("{name}:x"));
        let header = format!("Send {quote}Authorization: Basic {encoded}{quote} with each request.");
        let result = validate(&path, &header);
        prop_assert!(result.is_err_and(|err| err.message.contains("credentials")));
        let pair = format!("Send {quote}Basic {encoded}{quote} with each request.");
        prop_assert!(validate(&path, &pair).is_err_and(|err| err.message.contains("credentials")));
        let assignment = format!("header=Basic {encoded}");
        prop_assert!(validate(&path, &assignment).is_err_and(|err| err.message.contains("credentials")));
        let reference = format!("Reject requests without an {quote}Authorization:{quote} header.");
        prop_assert!(validate(&path, &reference).is_ok());
    }

    #[test]
    fn role_validation_distinguishes_issue_and_status_numbers_from_credential_values(
        issue in 1_u32..=u32::MAX,
        status in 100_u16..600,
    ) {
        let path = key("global/roles/reviewer.md");
        for text in [
            format!("Keep checks basic. #{issue} covers the rest."),
            format!("## Basic\n\n{issue} lines at most."),
            format!("Token: see #{issue} for the rules."),
            format!("Check authorization: see #{issue} for the rules."),
            format!("- **Authorization:** see #{issue} for the rules."),
            format!("- **Password:** see #{issue} for the rules."),
            format!("- **Authorization:** return {status} for this request."),
            format!("Check authorization: return {status}."),
            format!("- **Authorization:** return {status}."),
        ] {
            prop_assert!(validate(&path, &text).is_ok(), "{}", text);
        }
        for text in [
            format!("Authorization: Custom {status}"),
            format!("Send this bearer token:\n\n    example{issue}"),
            format!("Send this bearer token:\n```text\nexample{issue}\n```"),
            format!("Use Bearer\n\n    example{issue}"),
            format!("Use bearer token\n~~~text\nexample{issue}\n~~~"),
        ] {
            let result = validate(&path, &text);
            prop_assert!(result.is_err_and(|err| err.message.contains("credentials")));
        }
    }
}

#[test]
fn team_targets_cannot_save_credentials_in_plain_or_escaped_fields() {
    let path = "global/teams/check.json";
    let refused = [
        "https://example:example@example.org/",
        "https://example.org/?token=example123",
        "Authorization: Basic ZXhhbXBsZTpleGFtcGxl",
        "password=example123",
        r"api_key\u003dexample123",
        r"x-api-key\u003aexample123",
        "password:example123",
    ]
    .map(|model| {
        let text = format!(
            r#"{{"members":[{{"role":"reviewer","target":{{"instance":"work","model":"{model}","effort":"high"}}}}]}}"#
        );
        Home::new()
            .request(edit(path, None, &text))
            .is_err_and(|error| error.message.contains("credentials"))
    });
    assert_eq!(refused, [true; 7]);
}

#[test]
fn escaped_team_fields_cannot_hide_credentials_or_private_values_in_the_agent_home() {
    let home = Home::new();
    let path = "global/teams/check.json";
    let saved = r#"{"members":[{"role":"\u0073k-example"}]}"#;
    let error = home.request(edit(path, None, saved)).unwrap_err();
    assert!(error.message.contains("credentials"));
    let error = home
        .request(edit("machine/sk-example/roles/review.md", None, "Review the report."))
        .unwrap_err();
    assert!(error.message.contains("credentials"));
    let private = |text: &str| text.contains("example-value");
    for text in [
        r#"{"members":[{"role":"example-value"}]}"#,
        r#"{"members":[{"role":"\u0065xample-value"}]}"#,
        r#"{"members":[{"role":"tester","target":{"instance":"work","model":"test","effort":"\u0065xample-value"}}]}"#,
    ] {
        assert!(private_role_or_team(&key(path), text, private));
    }
    for path in [
        "global/roles/example-value.md",
        "global/teams/example-value.json",
        "machine/example-value/roles/review.md",
        "harness/example-value/teams/check.json",
        "project/example-value/roles/review.md",
    ] {
        assert!(private_role_or_team(&key(path), "Review the report.", private));
    }
}

#[test]
fn a_named_team_revises_explicitly_without_touching_a_role_or_skill_of_the_same_name() {
    let home = Home::new();
    let path = "global/teams/style.json";
    let first = r#"{"members":[{"role":"style"}]}"#;
    let second = r#"{"members":[{"role":"style"},{"role":"reviewer"}]}"#;
    home.save(SKILL, None, CHECK);
    home.save("global/roles/style.md", None, "Use the house style.");
    let original = home.save(path, None, first);
    let revised = home.save(path, Some(&original), second);
    assert!(home.request(edit(path, Some(&original), first)).is_err());
    assert_eq!(home.read(path, None), second);
    assert_eq!(home.read(path, Some(&original)), first);
    assert!(
        home.request(edit(
            path,
            Some(&revised),
            r#"{"members":[{"role":"style","history":[]}]}"#
        ))
        .is_err()
    );
    let scoped = "project/p-a/teams/style.json";
    home.save(scoped, None, first);
    let saved = Roster::read(Some(&home.0), None).unwrap();
    for (context, selected, count) in [(everywhere(), scoped, 1), (DefinitionContext::default(), path, 2)] {
        let teams = saved.teams(&context).unwrap();
        let team = teams.iter().find(|team| team.name == "style").unwrap();
        assert_eq!(team.source_label(), selected);
        assert_eq!(team.members.len(), count);
    }
    assert_eq!(home.read(SKILL, None), CHECK);
    assert_eq!(home.read("global/roles/style.md", None), "Use the house style.");
    fs::write(home.root().join(path), "An unfinished edit.").unwrap();
    assert!(home.request(recover(path, Some(&revised), &original)).is_err());
    assert_eq!(
        fs::read_to_string(home.root().join(path)).unwrap(),
        "An unfinished edit."
    );
}
