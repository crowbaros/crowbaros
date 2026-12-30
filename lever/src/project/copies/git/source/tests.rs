use super::*;
use crate::project::ProjectError;
use crate::project::copies::TIME_LIMIT;
use crate::project::copies::tests::repository::{git, put};
use crate::project::copies::tests::{Fixture, request};
use std::fs;

#[test]
fn git_reading_its_index_again_is_no_change_and_git_changing_it_is() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "note", "note");
    fixture.commit("first");
    let asked = request();
    let progress = Progress::new(&asked, None, &fixture.cancel, Instant::now() + TIME_LIMIT);
    let check = |during: &dyn Fn()| {
        let before = GitSource::open(source, &asked.start, "try", &progress)?.unwrap();
        let index = before.read_index(&asked.start)?;
        during();
        before.recheck(source, "try", index.as_ref(), &progress)
    };
    let index = source.join(".git/index");
    let written = |during: &dyn Fn()| {
        let old = index.metadata().unwrap().ino();
        during();
        assert_ne!(index.metadata().unwrap().ino(), old);
    };
    check(&|| written(&|| drop(git(source, &["update-index", "--force-write-index"])))).unwrap();
    let lock = source.join(".git/index.lock");
    std::thread::scope(|scope| {
        fs::write(&lock, "").unwrap();
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            fs::remove_file(&lock).unwrap();
        });
        check(&|| {}).unwrap();
        assert!(!lock.exists());
    });
    let changes: [&dyn Fn(); 4] = [
        &|| {
            put(source, "note", "staged");
            git(source, &["add", "note"]);
        },
        &|| drop(git(source, &["commit", "-q", "--allow-empty", "-m", "next"])),
        &|| drop(git(source, &["checkout", "-q", "-b", "next"])),
        &|| drop(git(source, &["update-index", "--chmod=+x", "note"])),
    ];
    for change in changes {
        assert!(matches!(check(change), Err(ProjectError::SourceChanged(_))));
    }
}

#[test]
fn line_ending_settings_are_read_as_git_reads_them() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let config = source.join(".git/config");
    let start = fs::read_to_string(&config).unwrap();
    let asked = request();
    let progress = Progress::new(&asked, None, &fixture.cancel, Instant::now() + TIME_LIMIT);
    for (lines, autocrlf, eol) in [
        ("", None, None),
        ("[core]\n\tautocrlf = true\n", Some("true"), None),
        ("[core]\n\tautocrlf\n", Some("true"), None),
        ("[CORE] AutoCRLF = \"input\" ; note\n", Some("input"), None),
        (
            "[core]\n\tautocrlf = on # note\n\teol = CRLF\n",
            Some("true"),
            Some("crlf"),
        ),
        ("[core]\n\tautocrlf = yes\n\tautocrlf = 0\n", Some("false"), None),
        ("[core \"other\"]\n\tautocrlf = true\n[user]\n\teol = lf\n", None, None),
    ] {
        fs::write(&config, format!("{start}{lines}")).unwrap();
        let read = GitSource::open(source, &asked.start, "try", &progress)
            .unwrap()
            .unwrap()
            .line_endings();
        let expected = [("core.autocrlf", autocrlf), ("core.eol", eol)];
        let expected: Vec<_> = expected
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?.to_owned())))
            .collect();
        assert_eq!(read, expected, "{lines}");
        for (name, value) in read {
            let kind = if value == "true" || value == "false" {
                "--bool"
            } else {
                "--no-type"
            };
            let said = git(source, &["config", kind, name]);
            assert_eq!(said.to_ascii_lowercase(), value, "{lines}");
        }
    }
}
