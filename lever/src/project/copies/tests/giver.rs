use super::repository::{at, below, delegate, git, message, put};
use super::*;

fn from(source: &Path, part: &str) -> CopySource {
    let mut given = delegate(source);
    given.task.as_mut().unwrap().from = folder(&source.join(part));
    given
}

fn starts() -> [CreateProjectCopy; 2] {
    [CopyStart::Current, CopyStart::Revision("HEAD".into())].map(|start| CreateProjectCopy { start, ..request() })
}

fn left_out(source: &Path, part: &str, advice: &str) -> String {
    let (root, folder) = (source.display(), source.join(part));
    format!(
        "This thread works in {}, which this copy of {root} would leave out. {advice}",
        folder.display()
    )
}

const ELSEWHERE: &str = "Work in the folder, or ask the person to add it as a project.";

#[test]
fn a_copy_is_refused_when_a_repository_of_its_own_holds_the_givers_folder() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, ".gitignore", "/.worktrees/\n");
    put(source, "module/note", "of the project");
    let first = fixture.commit("first");
    git(source, &["worktree", "add", "-q", ".worktrees/feature"]);
    put(source, ".worktrees/feature/page", "the work under review");
    git(&fixture.root, &["clone", "-q", "source", "source/nested"]);
    put(source, "nested/part/note", "not committed");
    git(&fixture.root, &["clone", "-q", "source", "source/module/sub"]);
    git(
        source,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{first},module/sub"),
        ],
    );
    git(source, &["commit", "-q", "-m", "a submodule"]);
    for (part, repository) in [
        (".worktrees/feature", ".worktrees/feature"),
        ("nested", "nested"),
        ("nested/part", "nested"),
        ("module/sub", "module/sub"),
    ] {
        for asked in starts() {
            let said = message(fixture.made(&asked, from(source, part)));
            let repository = source.join(repository);
            let expected = format!(
                "This thread works in {}, and a copy of {} leaves out the Git repository in {repository}. Work in the folder, or ask the person to add {repository} as a project.",
                source.join(part).display(),
                source.display(),
                repository = repository.display()
            );
            assert_eq!(said, expected, "{asked:?}");
        }
    }
    fixture.empty();
    for asked in starts() {
        let copy = fixture.made(&asked, from(source, "module")).unwrap();
        assert_eq!(fs::read(at(&copy).join("module/note")).unwrap(), b"of the project");
    }
}

#[test]
fn a_plain_folder_with_a_repository_in_it_gives_no_copy_from_there() {
    let fixture = Fixture::new();
    let source = &fixture.source;
    put(source, "book/page", "text");
    git(&source.join("book"), &["init", "-q"]);
    let said = message(fixture.made(&request(), from(source, "book")));
    assert!(said.contains("leaves out the Git repository in"), "{said}");
    fixture.empty();
    fixture.made(&request(), delegate(source)).unwrap();
}

#[test]
fn a_copy_that_would_not_have_the_givers_folder_is_refused_with_what_helps() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, ".gitignore", "/ignored/\n/emptied/*\n");
    put(source, "part/note", "committed");
    fixture.commit("first");
    for part in ["ignored", "emptied", "build", "secrets", "untracked"] {
        put(source, format!("{part}/note"), "not committed");
    }
    fs::create_dir(source.join("empty")).unwrap();
    let [current, clean] = &starts();
    for part in ["ignored", "emptied", "build", "secrets"] {
        let said = message(fixture.made(current, from(source, part)));
        assert_eq!(said, left_out(source, part, ELSEWHERE));
    }
    for part in ["ignored", "emptied", "build", "secrets", "untracked", "empty"] {
        let said = message(fixture.made(clean, from(source, part)));
        assert_eq!(said, left_out(source, part, "Leave out start."));
    }
    for asked in starts() {
        for exclude in ["part", "part/note"] {
            let mut asked = asked.clone();
            asked.exclude = vec![exclude.into()];
            let said = message(fixture.made(&asked, from(source, "part")));
            assert!(said.starts_with("This thread works in "), "{said}");
            assert_eq!(said.ends_with(" Take it out of exclude."), exclude == "part", "{said}");
        }
    }
    fixture.empty();
    for (asked, part) in [
        (current, "part"),
        (clean, "part"),
        (current, "untracked"),
        (current, "empty"),
    ] {
        let copy = fixture.made(asked, from(source, part)).unwrap();
        assert!(at(&copy).join(part).is_dir(), "{part}");
    }
}

#[test]
fn a_copy_of_a_copy_has_the_folder_its_giver_works_in() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "part/note", "committed");
    fixture.commit("first");
    let first = fixture.made(&request(), delegate(source)).unwrap();
    git(at(&first), &["clone", "-q", ".", "nested"]);
    let given = |part: &str| {
        let mut given = below(&first);
        given.task.as_mut().unwrap().from = folder(&at(&first).join(part));
        given
    };
    fixture.made(&request(), given("part")).unwrap();
    let said = message(fixture.made(&request(), given("nested")));
    assert!(said.contains("leaves out the Git repository in"), "{said}");
}
