use super::*;
use crowbar_protocol::lever::ComparedCommit;
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const SETTINGS: &[&str] = &[".claude/settings.json", ".claude/settings.local.json"];

fn run(root: &Path, global: Option<&Path>, args: &[&OsStr]) -> std::process::Output {
    in_repository("git", root, global).args(args).output().unwrap()
}

fn in_repository(program: &str, root: &Path, global: Option<&Path>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .envs([
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "maintenance.auto"),
            ("GIT_CONFIG_VALUE_0", "false"),
        ])
        .env("GIT_CONFIG_GLOBAL", global.unwrap_or(Path::new("/dev/null")))
        .envs([("GIT_AUTHOR_NAME", "Test"), ("GIT_AUTHOR_EMAIL", "test@example.org")])
        .envs([
            ("GIT_COMMITTER_NAME", "Test"),
            ("GIT_COMMITTER_EMAIL", "test@example.org"),
        ])
        .current_dir(root);
    command
}

fn git_as(root: &Path, global: Option<&Path>, args: &[&str]) -> Vec<u8> {
    let args: Vec<_> = args.iter().map(OsStr::new).collect();
    let out = run(root, global, &args);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {said}");
    out.stdout
}

pub(in crate::project::copies) fn git(root: &Path, args: &[&str]) -> String {
    String::from_utf8(git_as(root, None, args))
        .unwrap()
        .trim_end()
        .to_owned()
}

fn git_on(root: &Path, args: &[&str], path: &Path) {
    let mut args: Vec<_> = args.iter().map(OsStr::new).collect();
    args.push(path.as_os_str());
    let out = run(root, None, &args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

pub(in crate::project::copies) fn put(root: &Path, path: impl AsRef<Path>, data: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(at) = folders.pop() {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_owned();
            if name == Path::new(".git") {
                continue;
            }
            let kind = path.symlink_metadata().unwrap();
            assert!(!kind.is_symlink(), "{path:?}");
            if kind.is_dir() {
                folders.push(path);
            } else {
                found.insert(name, fs::read(path).unwrap());
            }
        }
    }
    found
}

pub(super) fn changed_in(copy: &Path, global: Option<&Path>) -> BTreeMap<PathBuf, char> {
    let (changed, said) = shown_in(copy, global);
    assert_eq!(said, "");
    changed
}

fn shown_in(copy: &Path, global: Option<&Path>) -> (BTreeMap<PathBuf, char>, String) {
    let shows = SHOW_CHANGES.replace("git diff ", "git diff --name-status --no-renames -z ");
    let index = fs::read(copy.join(".git/index")).unwrap();
    let out = in_repository("sh", copy, global).args(["-c", &shows]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{said}");
    assert_eq!(fs::read(copy.join(".git/index")).unwrap(), index);
    let diff = out.stdout;
    let fields: Vec<_> = diff.split(|byte| *byte == 0).filter(|f| !f.is_empty()).collect();
    let changed = fields
        .chunks(2)
        .map(|pair| (PathBuf::from(OsStr::from_bytes(pair[1])), pair[0][0] as char))
        .collect();
    (changed, said)
}

pub(super) fn delegate(source: &Path) -> CopySource {
    CopySource {
        project: folder(source),
        managed: None,
        saved: None,
        task: Some(CopyTask {
            parent: "t-parent".into(),
            from: folder(source),
            harness: "Claude Code".into(),
            settings: SettingsFiles {
                names: SETTINGS,
                ..SettingsFiles::NONE
            },
            person: PersonSettings {
                home: source.join("nobody"),
                folders: Vec::new(),
                files: Vec::new(),
                variables: Vec::new(),
            },
            acts_freely: true,
            lever_settings: None,
        }),
    }
}

pub(super) fn below(copy: &ProjectCopy) -> CopySource {
    let mut source = delegate(Path::new(&copy.source.path));
    source.managed = Some(Box::new(copy.clone()));
    source.task.as_mut().unwrap().from = copy.working.clone();
    source
}

impl Fixture {
    pub(in crate::project::copies) fn repository() -> Self {
        let fixture = Self::new();
        git(&fixture.source, &["init", "-q", "-b", "main"]);
        fixture
    }

    pub(in crate::project::copies) fn commit(&self, message: &str) -> String {
        git(&self.source, &["add", "-f", "-A"]);
        git(&self.source, &["commit", "-q", "--allow-empty", "-m", message]);
        git(&self.source, &["rev-parse", "HEAD"])
    }

    pub(super) fn made(&self, request: &CreateProjectCopy, source: impl Into<CopySource>) -> Result<ProjectCopy> {
        let mut made = None;
        self.copy(request, source, |copy| {
            made = Some(*copy);
            Ok(())
        })?;
        Ok(made.unwrap())
    }

    fn given(&self) -> ProjectCopy {
        self.made(&request(), delegate(&self.source)).unwrap()
    }
}

pub(super) fn at(copy: &ProjectCopy) -> &Path {
    Path::new(&copy.working.path)
}

fn named(copy: &ProjectCopy, reason: CopyExclusion) -> Vec<&str> {
    copy.exclusions
        .iter()
        .filter(|row| row.reason == reason)
        .flat_map(|row| row.examples.iter().map(String::as_str))
        .collect()
}

const NAMES: &[&[u8]] = &[
    b"plain.txt",
    b"dir/one.txt",
    b"dir/deep/two",
    b"two words ",
    b"tab\tname",
    b"new\nline.txt",
    b"#hash",
    b"!bang",
    b"-dash",
    b"star*",
    b"what?[x]",
    b"back\\slash",
    b"{brace}",
    b"\xff\xfebytes",
    "\u{43a}\u{43d}\u{438}\u{433}\u{430}.txt".as_bytes(),
    b".env",
    b"secrets/one.txt",
    b"secrets/two",
    b"server.key",
    b"build/kept.txt",
    b"target/deep/kept",
    b"skipped.log",
    b"mine.tmp",
    b"own.globby",
];

const TEXTS: &[&[u8]] = &[
    b"",
    b"one\n",
    b"one\ntwo\n",
    b"one\r\ntwo\r\n",
    b"mixed\r\nlines\n",
    b"\0\r\n\xff\n",
];

fn sensitive(path: &Path) -> bool {
    path.ancestors()
        .any(|part| excluded_name(part) == Some(CopyExclusion::Sensitive))
}

fn generated(path: &Path) -> bool {
    path.ancestors()
        .any(|part| excluded_name(part) == Some(CopyExclusion::Generated))
}

#[derive(Clone, Debug)]
struct State {
    committed: Option<usize>,
    staged: Step,
    working: Step,
    child: Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Keep,
    Edit,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kept {
    InTheFolder,
    Staged,
    Committed,
}

impl Arbitrary for Kept {
    type Parameters = ();
    type Strategy = proptest::sample::Select<Self>;

    fn arbitrary_with((): ()) -> Self::Strategy {
        proptest::sample::select(vec![Self::InTheFolder, Self::Staged, Self::Committed])
    }
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![3 => Just(Step::Keep), 1 => Just(Step::Edit), 1 => Just(Step::Delete)]
}

fn state() -> impl Strategy<Value = State> {
    let committed = proptest::option::weighted(0.7, 0..TEXTS.len());
    (committed, step(), step(), step()).prop_map(|(committed, staged, working, child)| State {
        committed,
        staged,
        working,
        child,
    })
}

fn take(root: &Path, path: &Path, step: Step, added: &str) {
    let full = root.join(path);
    match step {
        Step::Keep => {}
        Step::Edit => {
            let mut data = fs::read(&full).unwrap_or_default();
            data.extend_from_slice(added.as_bytes());
            put(root, path, data);
        }
        Step::Delete => {
            let _ = fs::remove_file(full);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, max_shrink_iters: 200, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn a_delegates_copy_has_the_work_no_secret_and_a_start_that_shows_only_its_own_changes(
        states in proptest::collection::vec(state(), NAMES.len()),
        attributes in proptest::sample::select(vec![
            "", "* text=auto\n", "*.txt text\n", "* text=auto eol=crlf\n", "*.txt eol=crlf\n", "* -text\n",
            "*.txt filter=own\n", "* text=auto filter=own\n",
        ]),
        shared_attributes: bool,
        attributes_later: bool,
        endings in proptest::sample::select(vec![None, Some("true"), Some("input"), Some("false")]),
        refreshed: bool,
        clean: bool,
        commits: bool,
        kept: [Kept; NAMES.len()],
        nested in proptest::option::of(any::<bool>()),
    ) {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let global = fixture.root.join("gitconfig");
        fs::write(fixture.root.join("global-ignore"), "*.globby\n").unwrap();
        fs::write(&global, format!("[core]\n\texcludesFile = {}\n", fixture.root.join("global-ignore").display())).unwrap();
        fs::write(source.join(".gitignore"), "*.log\n").unwrap();
        fs::write(source.join(".git/info/exclude"), "*.tmp\n").unwrap();
        let rules = if shared_attributes { ".gitattributes" } else { ".git/info/attributes" };
        git(source, &["config", "filter.own.clean", "tr nN Nn"]);
        let set_rules = || {
            put(source, rules, attributes);
            if let Some(value) = endings {
                git(source, &["config", "core.autocrlf", value]);
            }
        };
        if !attributes_later {
            set_rules();
        }
        let paths: Vec<_> = NAMES.iter().map(|name| PathBuf::from(OsString::from_vec(name.to_vec()))).collect();
        for (path, state) in paths.iter().zip(&states) {
            if let Some(text) = state.committed {
                put(source, path, TEXTS[text]);
            }
        }
        let head = fixture.commit("first");
        set_rules();
        let mut indexed = BTreeSet::new();
        for (path, state) in paths.iter().zip(&states) {
            take(source, path, state.staged, "staged private words\n");
            let exists = source.join(path).exists();
            if exists && (state.committed.is_some() || state.staged != Step::Keep) {
                git_on(source, &["add", "-f", "--"], path);
                indexed.insert(path.clone());
            } else if state.committed.is_some() {
                git_on(source, &["rm", "-q", "--cached", "--"], path);
            }
            take(source, path, state.working, "later private words\n");
        }
        if refreshed {
            git(source, &["status", "--porcelain"]);
        }
        let before = (files(source), fs::read(source.join(".git/index")).unwrap());

        let mut asked = request();
        if clean {
            asked.start = CopyStart::Revision("HEAD".into());
        }
        let copy = fixture.made(&asked, delegate(source)).unwrap();
        let path = at(&copy);
        prop_assert_eq!(&(files(source), fs::read(source.join(".git/index")).unwrap()), &before);
        prop_assert_eq!(git(path, &["rev-parse", "HEAD"]), head);

        let committed = |path: &Path| {
            let mut name = OsString::from("HEAD:");
            name.push(path);
            let out = run(source, None, &[OsStr::new("cat-file"), OsStr::new("blob"), &name]);
            out.status.success().then_some(out.stdout)
        };
        let mut expected = BTreeMap::new();
        for (path, state) in paths.iter().zip(&states) {
            let saved = state.committed.map(|_| committed(path).unwrap());
            let current = before.0.get(path);
            let ignored = [".log", ".tmp"].iter().any(|end| path.as_os_str().as_bytes().ends_with(end.as_bytes()));
            let found = if clean {
                saved
            } else if sensitive(path) {
                saved.filter(|_| indexed.contains(path) && current.is_some())
            } else {
                current.filter(|_| indexed.contains(path) || !ignored && !generated(path)).cloned()
            };
            if let Some(data) = found {
                expected.insert(path.clone(), data);
            }
        }
        let page = clean.then(|| committed(Path::new("page"))).flatten();
        expected.insert("page".into(), page.unwrap_or_else(|| b"original".to_vec()));
        expected.insert(".gitignore".into(), b"*.log\n".to_vec());
        if shared_attributes && !(clean && attributes_later) {
            let name = Path::new(".gitattributes");
            let saved = clean.then(|| committed(name)).flatten();
            expected.insert(name.into(), saved.unwrap_or_else(|| attributes.into()));
        }
        prop_assert_eq!(files(path), expected.clone());
        let objects = git_as(path, None, &["cat-file", "--batch-all-objects", "--batch"]);
        let private = |data: &[u8]| String::from_utf8_lossy(data).contains("private words");
        for (name, state) in paths.iter().zip(&states) {
            let edited = state.staged != Step::Keep || state.working != Step::Keep;
            if sensitive(name) && edited && let Some(data) = expected.get(name) {
                prop_assert!(!private(data));
            }
        }
        if clean {
            prop_assert!(!private(&objects));
        }
        for reference in ["HEAD", "lever-start", ""] {
            for name in paths.iter().filter(|path| sensitive(path)) {
                let mut name_in = OsString::from(format!("{reference}:"));
                name_in.push(name);
                let found = run(path, None, &[OsStr::new("cat-file"), OsStr::new("blob"), &name_in]);
                prop_assert!(!private(&found.stdout));
            }
        }

        let listed = git_as(path, None, &["ls-tree", "-r", "-z", "--name-only", "lever-start"]);
        let listed: BTreeSet<_> = listed.split(|byte| *byte == 0).filter(|name| !name.is_empty())
            .map(|name| PathBuf::from(OsStr::from_bytes(name))).collect();
        prop_assert_eq!(listed, expected.keys().cloned().collect::<BTreeSet<_>>());
        prop_assert_eq!(changed_in(path, Some(&global)), BTreeMap::new());

        for ((name, state), kept) in paths.iter().zip(&states).zip(kept) {
            take(path, name, state.child, "by the child\n");
            if state.child != Step::Edit || kept == Kept::InTheFolder {
                continue;
            }
            git_on(path, &["add", "-f", "--"], name);
            if kept == Kept::Committed {
                git_on(path, &["commit", "-q", "-m", "one", "--"], name);
            }
            take(path, name, Step::Edit, "after that\n");
        }
        if let Some(committed) = nested {
            let inside = path.join("another");
            put(&inside, "file", "in a repository of its own");
            git(&inside, &["init", "-q"]);
            if committed {
                git(&inside, &["add", "-A"]);
                git(&inside, &["commit", "-q", "-m", "its own"]);
            }
        }
        if commits && nested != Some(false) {
            git_as(path, Some(&global), &["add", "-A"]);
            git_as(path, Some(&global), &["commit", "-q", "--allow-empty", "-m", "by the child"]);
        }
        let mut changes = BTreeMap::new();
        if nested == Some(true) {
            changes.insert("another".into(), 'A');
        }
        for (name, state) in paths.iter().zip(&states) {
            let hidden = [".log", ".tmp", ".globby"].iter().any(|end| name.as_os_str().as_bytes().ends_with(end.as_bytes()));
            let in_head = || {
                let mut name_in = OsString::from("HEAD:");
                name_in.push(name);
                run(path, None, &[OsStr::new("cat-file"), OsStr::new("-e"), &name_in]).status.success()
            };
            let change = match (expected.contains_key(name), state.child) {
                (true, Step::Edit) => 'M',
                (true, Step::Delete) => 'D',
                (false, Step::Edit) if !hidden || in_head() => 'A',
                _ => continue,
            };
            changes.insert(name.clone(), change);
        }
        let working = files(path);
        let (shown, said) = shown_in(path, Some(&global));
        prop_assert_eq!(shown, changes);
        prop_assert_eq!(said.contains("error: 'another/'"), nested == Some(false), "{}", said);
        prop_assert!(nested.is_some() || said.is_empty(), "{}", said);
        prop_assert_eq!(files(path), working);
        git(path, &["fsck", "--no-dangling"]);
    }
}

pub(super) fn message(result: Result<ProjectCopy>) -> String {
    result.unwrap_err().message().to_owned()
}

fn allow_running(path: &Path, allowed: bool) {
    let mode = if allowed { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

pub(super) fn pipe(path: &Path) {
    rustix::fs::mkfifoat(rustix::fs::CWD, path, rustix::fs::Mode::RUSR).unwrap();
}

fn becomes_a_file(root: &Path, name: &str) {
    let outside = root.parent().unwrap();
    fs::rename(root.join(name), outside.join("before")).unwrap();
    put(root, name, "now a file");
}

fn large(root: &Path, name: &str, size: u64) {
    File::create(root.join(name)).unwrap().set_len(size).unwrap();
}

#[test]
fn a_copy_holds_the_commit_to_compare_with_from_its_own_folder_or_the_project() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "old", "old");
    put(source, "private", "left out");
    let first = fixture.commit("first");
    put(source, "page", "second");
    fs::remove_file(source.join("old")).unwrap();
    let second = fixture.commit("second");
    git(source, &["checkout", "-q", "--orphan", "other"]);
    let unrelated = fixture.commit("unrelated");
    git(source, &["checkout", "-q", "main"]);
    put(source, "page", "edited");
    put(source, "new", "untracked");
    let compared = |id: &str| CreateProjectCopy {
        compare_with: Some(id.into()),
        ..request()
    };
    let shows = |copy: &ProjectCopy| {
        git(
            at(copy),
            &["diff", "--name-status", "--no-renames", "lever-base", "lever-start"],
        )
    };

    let copy = fixture
        .made(&compared(&first.to_uppercase()), delegate(source))
        .unwrap();
    let same = ComparedCommit {
        source_revision: first.clone(),
        revision: first.clone(),
    };
    assert_eq!(copy.git.as_ref().unwrap().compared, Some(same));
    assert_eq!(git(at(&copy), &["rev-parse", "lever-base"]), first);
    assert_eq!(shows(&copy), "A\tnew\nD\told\nM\tpage");
    assert_eq!(git(at(&copy), &["show", "lever-base:old"]), "old");
    assert_eq!(
        git(at(&copy), &["diff", "--name-status", "HEAD", "lever-start"]),
        "A\tnew\nM\tpage"
    );
    assert_eq!(
        git(at(&copy), &["status", "--porcelain"]),
        git(source, &["status", "--porcelain"])
    );
    assert_eq!(
        git(at(&copy), &["for-each-ref", "refs/heads", "refs/tags"])
            .lines()
            .count(),
        1
    );
    git(at(&copy), &["fsck", "--no-dangling"]);
    assert!(copy.exclusions.is_empty(), "{:?}", copy.exclusions);
    let other = fixture.made(&compared(&unrelated), delegate(source)).unwrap();
    assert_eq!(git(at(&other), &["rev-parse", "lever-base"]), unrelated);
    git(at(&other), &["fsck", "--no-dangling"]);

    let mut without = compared(&first);
    without.exclude = vec!["private".into()];
    let without = fixture.made(&without, folder(source)).unwrap();
    let kept = without.git.as_ref().unwrap().compared.as_ref().unwrap();
    assert_eq!(kept.source_revision, first);
    assert_eq!(git(at(&without), &["rev-parse", "lever-base"]), kept.revision);
    assert_eq!(
        git(at(&without), &["ls-tree", "--name-only", "lever-base"]),
        "old\npage"
    );
    assert!(
        run(
            at(&without),
            None,
            &["rev-parse", "--verify", "lever-start"].map(OsStr::new)
        )
        .stdout
        .is_empty()
    );

    for (id, revision) in [(&first, &first), (&second, &second), (&unrelated, &unrelated)] {
        let nested = fixture.made(&compared(id), below(&copy)).unwrap();
        assert_eq!(git(at(&nested), &["rev-parse", "lever-base"]), *revision);
        assert_eq!(nested.source, folder(source));
        assert_eq!(files(at(&nested)), files(at(&copy)));
        assert!(!at(&nested).join(".git/lever-project").exists() && !at(&nested).join(".git/lever-source").exists());
        git(at(&nested), &["fsck", "--no-dangling"]);
    }
    let own = git(at(&copy), &["rev-parse", "lever-start"]);
    let nested = fixture.made(&compared(&own), below(&copy)).unwrap();
    assert_eq!(git(at(&nested), &["diff", "lever-base", "lever-start"]), "");

    let tree = git(source, &["rev-parse", "HEAD^{tree}"]);
    let before = fs::read_dir(fixture.state.join("copies")).unwrap().count();
    let missing = "0123456789012345678901234567890123456789";
    for id in [missing, &tree] {
        let said = message(fixture.made(&compared(id), delegate(source)));
        let expected = format!("Commit {} is not in {}. Fetch it", &id[..12], source.display());
        assert!(said.starts_with(&expected), "{said}");
        let said = message(fixture.made(&compared(id), below(&copy)));
        assert!(said.contains("or its project. Fetch it"), "{said}");
    }
    assert_eq!(fs::read_dir(fixture.state.join("copies")).unwrap().count(), before);
    for short in ["main", "HEAD", &first[..12], "", &format!("{first} ")] {
        let refused = validate(&compared(short)).unwrap_err();
        assert!(matches!(refused, ProjectError::Invalid(_)));
        assert!(refused.message().contains("full commit ID"));
    }
    validate(&compared(&first)).unwrap();
}

#[test]
fn only_a_copy_of_a_repository_takes_a_commit_to_compare_with() {
    let fixture = Fixture::new();
    let mut asked = request();
    asked.compare_with = Some("0123456789012345678901234567890123456789".into());
    let refused = fixture.made(&asked, delegate(&fixture.source)).unwrap_err();
    assert!(matches!(refused, ProjectError::Invalid(_)), "{refused:?}");
    fixture.empty();
    let copy = fixture.given();
    assert_eq!((copy.git.as_ref(), copy.files), (None, 1));
    assert!(!at(&copy).join(".git").exists());
}

#[test]
fn files_too_large_to_compare_are_in_the_copy_and_named_and_stay_out_of_the_diff() {
    const LARGE: u64 = MAX_BLOB as u64 + 1;
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "grew", "small");
    put(source, ".git/info/exclude", "*.tmp");
    fixture.commit("first");
    large(source, "grew", LARGE);
    large(source, "film [1]*.mov ", LARGE);
    large(source, "film 1.mov", 10);
    put(source, "left.tmp", "ignored");
    let copy = fixture.given();
    assert_eq!(named(&copy, CopyExclusion::Uncompared), ["film [1]*.mov ", "grew"]);
    for name in ["grew", "film [1]*.mov "] {
        assert_eq!(at(&copy).join(name).metadata().unwrap().len(), LARGE);
    }
    assert_eq!(git(at(&copy), &["show", "lever-start:grew"]), "small");
    git(at(&copy), &["read-tree", "lever-start"]);
    let status = git(at(&copy), &["status", "--porcelain"]);
    assert_eq!(status, "A  \"film 1.mov\"\n M grew");

    let again = fixture.made(&request(), below(&copy)).unwrap();
    assert_eq!(files(at(&again)), files(at(&copy)));
    assert_eq!(named(&again, CopyExclusion::Uncompared), ["film [1]*.mov ", "grew"]);
    let rules = |copy: &ProjectCopy| fs::read_to_string(at(copy).join(".git/info/exclude")).unwrap();
    assert_eq!(rules(&again), rules(&copy));
    assert!(rules(&copy).starts_with("*.tmp\n"));

    let person = fixture.made(&request(), folder(source)).unwrap();
    assert!(named(&person, CopyExclusion::Uncompared).is_empty());
    assert_eq!(files(at(&person)), files(at(&copy)));
    let refs = git(at(&person), &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, format!("refs/heads/lever/{}", person.id));
}

#[test]
fn an_edit_to_a_committed_file_with_a_sensitive_name_stays_out_and_is_named() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    for name in [
        ".env",
        "edited.key",
        "staged.key",
        "deleted.pem",
        "same.pem",
        "secrets/tests.rs",
        "secrets/linked",
        "secrets/shared",
        "mode.key",
        "secrets/staged-mode",
        "secrets/run",
    ] {
        put(source, name, "committed\n");
    }
    allow_running(&source.join("secrets/run"), true);
    let head = fixture.commit("first");
    put(source, "edited.key", "private");
    put(source, "staged.key", "private");
    git(source, &["add", "staged.key"]);
    put(source, "staged.key", "committed\n");
    put(source, "secrets/tests.rs", "private");
    put(source, "secrets/new", "private");
    put(source, "secrets/deep/new", "private");
    put(source, "other/secrets/new", "private");
    put(source, "added.key", "private");
    git(source, &["add", "added.key", "other"]);
    allow_running(&source.join("mode.key"), true);
    allow_running(&source.join("secrets/staged-mode"), true);
    git(source, &["add", "secrets/staged-mode"]);
    allow_running(&source.join("secrets/staged-mode"), false);
    fs::remove_file(source.join("deleted.pem")).unwrap();
    fs::remove_file(source.join("secrets/linked")).unwrap();
    put(&fixture.root, "outside", "private");
    symlink(fixture.root.join("outside"), source.join("secrets/linked")).unwrap();
    fs::hard_link(source.join("secrets/shared"), fixture.root.join("shared")).unwrap();
    let copy = fixture.made(&request(), folder(source)).unwrap();
    assert_eq!(copy.git.as_ref().unwrap().base_revision.as_ref(), Some(&head));
    assert_eq!(
        named(&copy, CopyExclusion::SensitiveEdit),
        [
            "edited.key",
            "mode.key",
            "secrets/staged-mode",
            "secrets/tests.rs",
            "staged.key"
        ]
    );
    let modes = git(
        at(&copy),
        &["ls-files", "--stage", "mode.key", "secrets/staged-mode", "secrets/run"],
    );
    let modes: Vec<_> = modes.lines().map(|line| &line[..6]).collect();
    assert_eq!(modes, ["100644", "100755", "100644"]);
    assert_eq!(git(at(&copy), &["diff", "--name-only", "--diff-filter=MT"]), "");
    assert_eq!(
        named(&copy, CopyExclusion::Sensitive),
        ["added.key", "other/secrets", "secrets/deep"]
    );
    assert_eq!(named(&copy, CopyExclusion::Link), ["secrets/linked", "secrets/shared"]);
    let found = files(at(&copy));
    let names: Vec<_> = found.keys().map(|path| path.to_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            ".env",
            "edited.key",
            "mode.key",
            "page",
            "same.pem",
            "secrets/run",
            "secrets/staged-mode",
            "secrets/tests.rs",
            "staged.key"
        ]
    );
    assert!(found.values().all(|data| data == b"committed\n" || data == b"original"));
    let objects = git_as(at(&copy), None, &["cat-file", "--batch-all-objects", "--batch"]);
    assert!(!String::from_utf8_lossy(&objects).contains("private"));
    let edits = copy
        .exclusions
        .iter()
        .find(|row| row.reason == CopyExclusion::SensitiveEdit)
        .unwrap();
    assert_eq!(
        edits.line(),
        "5 edits to committed files with sensitive names (edited.key, mode.key, secrets/staged-mode, secrets/tests.rs, staged.key)"
    );
}

#[test]
fn sensitive_files_keep_the_committed_bytes_and_mode_even_when_the_comparison_matches() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let mut working = vec![0xff; 64 * 1024 - 1];
    let mut committed = working.clone();
    working.extend_from_slice(b"\r\n\0\r\r\nline\n\r");
    committed.extend_from_slice(b"\n\0\r\nline\n\r");
    put(source, ".env", &committed);
    put(source, "exact.key", &working);
    put(source, "reverse.key", &working);
    put(source, "changed.pem", &committed);
    put(source, "mode.key", b"");
    put(source, "large.key", b"kept");
    allow_running(&source.join("mode.key"), true);
    fixture.commit("binary files");
    let mut expected = files(source);
    expected.insert("page".into(), b"ordinary edit".to_vec());
    put(source, "page", b"ordinary edit");
    put(source, ".env", &working);
    put(source, "reverse.key", &committed);
    working.push(b'!');
    put(source, "changed.pem", &working);
    allow_running(&source.join("mode.key"), false);
    large(source, "large.key", MAX_BLOB as u64 + 1);
    let edit = git(source, &["hash-object", "changed.pem"]);
    let tree = git(source, &["rev-parse", "HEAD^{tree}"]);
    for ignore_modes in [false, true] {
        let mode = if ignore_modes { "false" } else { "true" };
        git(source, &["config", "core.fileMode", mode]);
        let copy = fixture.made(&request(), folder(source)).unwrap();
        let mut edits = vec!["changed.pem", "large.key", "reverse.key"];
        if !ignore_modes {
            edits.insert(2, "mode.key");
        }
        assert_eq!(named(&copy, CopyExclusion::SensitiveEdit), edits);
        assert!(files(at(&copy)) == expected);
        assert!(files::is_executable(&fs::metadata(at(&copy).join("mode.key")).unwrap()));
        assert_eq!(git(at(&copy), &["write-tree"]), tree);
        let objects = git(
            at(&copy),
            &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"],
        );
        assert!(!objects.lines().any(|id| id == edit));
    }
}

#[test]
fn a_bad_sensitive_blob_never_falls_back_to_the_working_file() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, ".env", "committed bytes");
    fixture.commit("settings");
    put(source, ".env", "working edit");
    let id = git(source, &["rev-parse", "HEAD:.env"]);
    let object = source.join(".git/objects").join(&id[..2]).join(&id[2..]);
    allow_running(&object, false);
    fs::write(&object, b"damaged").unwrap();
    assert!(fixture.made(&request(), folder(source)).is_err());
    fixture.empty();
    fs::remove_file(object).unwrap();
    assert!(fixture.made(&request(), folder(source)).is_err());
    fixture.empty();
    assert_eq!(fs::read(source.join(".env")).unwrap(), b"working edit");
}

#[test]
fn a_committed_file_too_large_for_a_copy_is_named_and_can_be_left_out() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    for (name, size, shown) in [
        ("build/film", MAX_BLOB as u64 + 1, "64.1"),
        ("dist/film", 2 * MAX_BLOB as u64 + 1, "128.1"),
        ("secrets/film", MAX_BLOB as u64 + 1, "64.1"),
    ] {
        fs::create_dir_all(source.join(name).parent().unwrap()).unwrap();
        large(source, name, size);
        git(source, &["config", "core.compression", "0"]);
        fixture.commit(name);
        let mut asked = request();
        let said = message(fixture.made(&asked, folder(source)));
        assert_eq!(
            said,
            format!(
                "{name} is {shown} MiB. A copy can have committed files of up to 64 MiB. Work in the project’s folder, or ask the Agent for a copy without this file."
            )
        );
        fixture.empty();
        asked.exclude = vec![name.into()];
        let copy = fixture.made(&asked, folder(source)).unwrap();
        assert_eq!(named(&copy, CopyExclusion::Requested), [name]);
        fs::rename(at(&copy), fixture.root.join(format!("made-{}", copy.id))).unwrap();
        fs::remove_file(source.join(name)).unwrap();
        git(
            source,
            &["commit", "-q", "-a", "--amend", "--allow-empty", "-m", "without"],
        );
    }
}

#[test]
fn a_committed_file_of_any_claimed_size_is_refused_with_that_size() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "film", "small");
    fixture.commit("first");
    let id = git(source, &["rev-parse", "HEAD:film"]);
    let path = source.join(".git/objects").join(&id[..2]).join(&id[2..]);
    allow_running(&path, false);
    for (size, shown) in [
        (u64::MAX / 10 + 1, "1759218604441.7"),
        (i64::MAX as u64, "8796093022208.0"),
    ] {
        let object = format!("blob {size}\0small");
        let length = object.len() as u8;
        let stored = [0x78, 0x01, 0x01, length, 0, !length, 0xff];
        fs::write(&path, [&stored, object.as_bytes()].concat()).unwrap();
        let said = message(fixture.made(&request(), folder(source)));
        assert!(said.starts_with(&format!("film is {shown} MiB. ")), "{said}");
        fixture.empty();
    }
}

#[test]
fn a_name_that_could_change_how_a_message_reads_is_never_shown() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    git(source, &["config", "core.compression", "0"]);
    for name in [
        "film\nis fine.",
        "film\u{1b}[2J",
        "film\u{202e}gpj",
        "film\u{2066}gpj",
        "film\u{200f}gpj",
    ] {
        large(source, name, MAX_BLOB as u64 + 1);
        fixture.commit("film");
        let said = message(fixture.made(&request(), folder(source)));
        assert!(said.starts_with("A committed file is 64.1 MiB. "), "{said:?}");
        fs::remove_file(source.join(name)).unwrap();
        git(source, &["commit", "-q", "-a", "-m", "without"]);

        put(source, Path::new(name).join("page"), "inner");
        let inside = CopySource {
            task: delegate(source).task.map(|task| CopyTask {
                from: folder(&source.join(name)),
                ..task
            }),
            ..delegate(source)
        };
        put(source, Path::new(name).join(SETTINGS[0]), "denies");
        let said = message(fixture.made(&request(), inside));
        assert!(
            said.starts_with("A copy can’t take a settings file, which "),
            "{said:?}"
        );
        let from = folder(&source.join(name));
        let said = kept_changing(&from, &CopyStart::Current).message().to_owned();
        assert!(said.starts_with("Files in this folder kept changing "), "{said:?}");
        fs::remove_dir_all(source.join(name)).unwrap();

        symlink("page", source.join(name)).unwrap();
        let copy = fixture.made(&request(), folder(source)).unwrap();
        let link = copy.exclusions.iter().find(|row| row.reason == CopyExclusion::Link);
        let link = link.unwrap();
        assert_eq!((link.count, link.examples.len()), (1, 0));
        fs::remove_file(source.join(name)).unwrap();
        fs::rename(at(&copy), fixture.root.join(&copy.id)).unwrap();
    }
}

#[test]
fn a_git_object_whose_file_is_far_larger_than_what_it_holds_is_refused_before_it_is_read() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "inside/note", "small");
    put(source, "inside/file.key", "committed");
    fixture.commit("first");
    for (name, limit) in [
        ("HEAD", git::MAX_METADATA),
        ("HEAD^{tree}", git::MAX_METADATA),
        ("HEAD:inside", git::MAX_METADATA),
        ("HEAD:inside/note", MAX_BLOB),
        ("HEAD:inside/file.key", MAX_BLOB),
    ] {
        let id = git(source, &["rev-parse", name]);
        let id = id.trim();
        let path = source.join(".git/objects").join(&id[..2]).join(&id[2..]);
        allow_running(&path, false);
        let object = File::options().write(true).open(&path).unwrap();
        let whole = object.metadata().unwrap().len();
        let refused = |bytes: u64| {
            object.set_len(bytes).unwrap();
            let said = message(fixture.made(&request(), folder(source)));
            fixture.empty();
            said
        };
        let most = 2 * limit as u64;
        let damaged = format!(
            "The Git object {id} is damaged: its file is far larger than what it holds. Check the repository with git fsck."
        );
        assert_eq!(refused(most + 1), damaged, "{name}");
        assert_ne!(refused(most), damaged, "{name}");
        object.set_len(whole).unwrap();
    }
    let copy = fixture.made(&request(), folder(source)).unwrap();
    assert_eq!(fs::read(at(&copy).join("inside/note")).unwrap(), b"small");
    assert_eq!(fs::read(at(&copy).join("inside/file.key")).unwrap(), b"committed");
}

#[test]
fn a_copy_shows_no_mode_changes_when_the_project_ignores_them() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    for name in ["run", "plain", "server.key"] {
        put(source, name, name);
    }
    allow_running(&source.join("run"), true);
    fixture.commit("first");
    let turn = || {
        allow_running(&source.join("run"), false);
        allow_running(&source.join("plain"), true);
        allow_running(&source.join("server.key"), true);
    };
    turn();
    put(source, "new", "new");
    allow_running(&source.join("new"), true);
    for (ignored, shown) in [("true", " M plain\n M run\n?? new"), ("false", "?? new")] {
        git(source, &["config", "core.fileMode", ignored]);
        for from in [CopySource::from(folder(source)), delegate(source)] {
            let is_delegate = from.task.is_some();
            let copy = fixture.made(&request(), from).unwrap();
            let status = String::from_utf8(git_as(at(&copy), None, &["status", "--porcelain"])).unwrap();
            assert_eq!(status.trim_end(), shown);
            let runs = |name: &str| at(&copy).join(name).metadata().unwrap().permissions().mode() & 0o100 != 0;
            assert_eq!(["run", "plain", "new"].map(runs), [false, true, true]);
            assert_eq!(
                named(&copy, CopyExclusion::SensitiveEdit).len(),
                usize::from(ignored == "true")
            );
            if is_delegate {
                assert_eq!(changed_in(at(&copy), None), BTreeMap::new());
                let changed = git(at(&copy), &["diff", "--name-only", "HEAD", "lever-start"]);
                assert_eq!(changed, if ignored == "true" { "new\nplain\nrun" } else { "new" });
                git(at(&copy), &["add", "-A"]);
                git(at(&copy), &["commit", "-q", "-m", "by the child"]);
                assert_eq!(git(at(&copy), &["diff", "--name-only", "lever-start", "HEAD"]), "");
            }
        }
    }
}

#[test]
fn a_committed_link_or_submodule_brings_nothing_of_a_folder_that_the_copy_leaves_out() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let first = fixture.commit("first");
    put(source, ".gitignore", "out/\n");
    fs::create_dir(source.join("build")).unwrap();
    fs::create_dir(source.join("out")).unwrap();
    symlink("../page", source.join("build/link")).unwrap();
    symlink("../page", source.join("out/link")).unwrap();
    let module = format!("160000,{first},build/module");
    git(source, &["add", "-f", ".gitignore", "build/link", "out/link"]);
    git(source, &["update-index", "--add", "--cacheinfo", &module]);
    git(source, &["commit", "-q", "-m", "links"]);
    fs::remove_file(source.join("out/link")).unwrap();
    put(source, "out/link", "now a file");
    for n in 0..500 {
        put(source, format!("build/{n}"), "built");
    }
    let asked = request();
    let mut progress = Progress::new(&asked, None, &fixture.cancel, Instant::now() + TIME_LIMIT);
    let root = open_folder(source).unwrap();
    let from = CopySource::from(folder(source));
    let stage = stage::Stage::new(&fixture.state, "c-one").unwrap();
    git::prepare(
        &root,
        &from,
        &Default::default(),
        &stage.directory,
        "c-one",
        &mut progress,
    )
    .unwrap();
    assert!(progress.visited.entries < 50, "{}", progress.visited.entries);
    drop(stage);
    let copy = fixture.given();
    let names: Vec<_> = files(at(&copy)).into_keys().collect();
    assert_eq!(names, [Path::new(".gitignore"), Path::new("page")]);
    for name in ["build", "out"] {
        assert!(!at(&copy).join(name).exists());
    }
    assert_eq!(named(&copy, CopyExclusion::Link), ["build/link", "out/link"]);
    assert_eq!(named(&copy, CopyExclusion::Generated), ["build"]);
    assert_eq!(named(&copy, CopyExclusion::Ignored), ["out"]);
    let listed = git(at(&copy), &["ls-tree", "-r", "--name-only", "lever-start"]);
    assert_eq!(listed, ".gitignore\npage");
    assert_eq!(git(at(&copy), &["ls-files"]), listed);
}

#[test]
fn a_copy_can_be_made_from_a_copy_whose_ignore_rules_are_as_long_as_they_can_be() {
    const LIMIT: usize = 64 * 1024;
    let marks = "# Too large to compare: start\n# Too large to compare: end\n".len();
    for (length, fits) in [(LIMIT - marks, true), (LIMIT - marks + 1, false), (LIMIT, false)] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        fixture.commit("first");
        let mut rules = format!("#{}\n", "-".repeat(98)).repeat(LIMIT / 100 + 1);
        rules.truncate(length - 1);
        rules.push('\n');
        put(source, ".git/info/exclude", &rules);
        large(source, "film", MAX_BLOB as u64 + 1);
        let copy = fixture.given();
        let kept = fs::read_to_string(at(&copy).join(".git/info/exclude")).unwrap();
        assert!(kept.starts_with(&rules) && kept.len() <= LIMIT);
        assert_eq!(kept.len() > rules.len(), fits);
        let again = fixture.made(&request(), below(&copy)).unwrap();
        assert_eq!(files(at(&again)), files(at(&copy)));
        assert_eq!(named(&again, CopyExclusion::Uncompared), ["film"]);
    }
}

#[test]
fn only_a_copy_of_current_files_that_kept_changing_suggests_a_commit() {
    let fixture = Fixture::repository();
    let from = folder(&fixture.source);
    let said = |start| kept_changing(&from, &start).message().to_owned();
    assert!(said(CopyStart::Current).ends_with("when that work ends, or start the copy from a commit."));
    for start in [
        CopyStart::Revision("HEAD".into()),
        CopyStart::Branch("main".into()),
        CopyStart::RemoteDefault,
    ] {
        assert!(said(start).ends_with("when that work ends."));
    }
}

#[test]
fn a_delegates_copy_takes_the_settings_that_limit_its_harness_from_the_folder_or_is_refused() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let (shared, local) = (SETTINGS[0], SETTINGS[1]);
    put(source, shared, "allows");
    put(source, ".gitignore", ".claude/*.local.json\n");
    put(source, "inner/page", "inner");
    fixture.commit("lax");
    put(source, shared, "denies");
    put(source, local, "denies here");
    let clean = CreateProjectCopy {
        start: CopyStart::Revision("HEAD".into()),
        ..request()
    };
    for asked in [&request(), &clean] {
        let copy = fixture.made(asked, delegate(source)).unwrap();
        assert_eq!(fs::read(at(&copy).join(shared)).unwrap(), b"denies");
        assert_eq!(fs::read(at(&copy).join(local)).unwrap(), b"denies here");
        assert_eq!(changed_in(at(&copy), None), BTreeMap::new());
        assert_eq!(git(at(&copy), &["show", &format!("lever-start:{shared}")]), "denies");
        assert!(!git(at(&copy), &["ls-tree", "-r", "--name-only", "lever-start"]).contains("local"));
        assert_eq!(git(at(&copy), &["show", &format!("HEAD:{shared}")]), "allows");
        assert!(named(&copy, CopyExclusion::Ignored).is_empty());
    }
    let person = fixture.made(&request(), folder(source)).unwrap();
    assert!(!at(&person).join(local).exists());

    let refused = |asked: &CreateProjectCopy, source: CopySource, file: &str| {
        let said = message(fixture.made(asked, source));
        assert_eq!(
            said,
            format!(
                "A copy can’t take {file}, which can limit what Claude Code may do here. Work in the folder, or ask the person."
            )
        );
    };
    for left_out in [".claude", local] {
        let mut asked = request();
        asked.exclude = vec![left_out.into()];
        refused(&asked, delegate(source), if left_out == local { local } else { shared });
    }
    let below = |name: &str| {
        let mut below = delegate(source);
        below.task.as_mut().unwrap().from = folder(&source.join(name));
        below
    };
    let copy = fixture.made(&request(), below("inner")).unwrap();
    assert_eq!(copy.from, [folder(&source.join("inner"))]);
    assert_eq!(copy.source, folder(source));
    fs::create_dir(source.join("inner/deep")).unwrap();
    put(source, "inner/.claude/settings.json", "denies");
    for from in ["inner", "inner/deep"] {
        refused(&request(), below(from), "inner/.claude/settings.json");
    }

    let kept = fixture.root.join("kept");
    fs::rename(source.join(local), &kept).unwrap();
    symlink(&kept, source.join(local)).unwrap();
    for asked in [&request(), &clean] {
        refused(asked, delegate(source), local);
    }
    fs::remove_file(source.join(local)).unwrap();
    fs::hard_link(&kept, source.join(local)).unwrap();
    refused(&request(), delegate(source), local);
    fs::remove_file(source.join(local)).unwrap();
    fs::remove_file(source.join(shared)).unwrap();
    for asked in [&request(), &clean] {
        let copy = fixture.made(asked, delegate(source)).unwrap();
        assert!(!at(&copy).join(shared).exists());
        assert_eq!(changed_in(at(&copy), None), BTreeMap::new());
    }
    fs::remove_dir(source.join(".claude")).unwrap();
    symlink(&fixture.root, source.join(".claude")).unwrap();
    refused(&request(), delegate(source), shared);
}

#[test]
fn a_settings_file_above_only_one_of_both_folders_refuses_a_delegates_copy() {
    use SettingsAbove::{Never, Repository, RepositoryOrRoot, Root};
    const REACHES: [SettingsAbove; 4] = [Never, Repository, RepositoryOrRoot, Root];
    const NAMES: &[&str] = &["tool.json", ".tool/config"];
    let made = |fixture: &Fixture, project: &Path, above: SettingsAbove| {
        let mut source = delegate(project);
        source.task.as_mut().unwrap().settings = SettingsFiles {
            names: NAMES,
            above,
            ..SettingsFiles::NONE
        };
        fixture
            .made(&request(), source)
            .map_err(|error| error.message().to_owned())
    };
    for (depth, name) in [("mono", NAMES[0]), ("mono/apps", NAMES[1])] {
        let fixture = Fixture::new();
        let project = fixture.root.join("mono/apps/one");
        put(&project, "page", "one");
        let file = fixture.root.join(depth).join(name);
        put(&fixture.root, &file, "denies");
        let (taken, lost, gained) = (
            Ok(()),
            Err(format!(
                "A copy can’t take {}, which can limit what Claude Code may do here. Work in the folder, or ask the person.",
                file.display()
            )),
            Err(format!(
                "Claude Code would follow {} in a copy, but not in {}. Work in the folder, or ask the person.",
                fixture.root.join(NAMES[0]).display(),
                project.display()
            )),
        );
        let check = |outcomes: [&std::result::Result<(), String>; 4]| {
            for (above, expected) in REACHES.into_iter().zip(outcomes) {
                let made = made(&fixture, &project, above).map(|_| ());
                assert_eq!(made, *expected, "{file:?} {above:?}");
            }
        };
        check([&taken, &taken, &lost, &lost]);
        fs::create_dir(fixture.root.join("mono/.git")).unwrap();
        check([&taken, &lost, &lost, &lost]);
        fs::rename(&file, fixture.root.join("moved")).unwrap();
        check([&taken; 4]);
        symlink(fixture.root.join("moved"), &file).unwrap();
        check([&taken, &lost, &lost, &lost]);
        fs::rename(&file, fixture.root.join("link")).unwrap();
        put(&fixture.root, NAMES[0], "above the repository");
        check([&taken, &taken, &gained, &taken]);
        fs::rename(fixture.root.join("link"), &file).unwrap();
        fs::rename(fixture.root.join("mono/.git"), project.join(".git")).unwrap();
        fs::create_dir(project.join(".git/info")).unwrap();
        fs::rename(project.join(".git"), fixture.root.join("mono/apps/.git")).unwrap();
        let (repository, or_root) = if depth == "mono" {
            (&taken, &gained)
        } else {
            (&lost, &lost)
        };
        check([&taken, repository, or_root, &lost]);
    }

    let fixture = Fixture::repository();
    fixture.commit("first");
    put(&fixture.root, NAMES[0], "denies");
    for above in REACHES {
        made(&fixture, &fixture.source, above).unwrap();
    }
    let around = Fixture::new();
    put(&around.root, NAMES[0], "holds in both");
    for repository in [false, true] {
        if repository {
            fs::create_dir(around.root.join(".git")).unwrap();
        }
        for above in REACHES {
            made(&around, &around.source, above).unwrap();
        }
    }
}

#[test]
fn a_copy_is_read_only_from_the_project_or_a_published_copy_and_keeps_where_the_work_was_given() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    let source = &fixture.source;
    let first = fixture.given();
    put(at(&first), "page", "in the first copy");
    put(at(&first), "sub/note", "new");
    let from = |managed: &Path, given: &Path| {
        let mut from = delegate(source);
        from.managed = Some(Box::new(ProjectCopy {
            working: folder(managed),
            ..first.clone()
        }));
        from.task.as_mut().unwrap().from = folder(given);
        from
    };
    let second = fixture
        .made(&request(), from(at(&first), &at(&first).join("sub")))
        .unwrap();
    assert_eq!(fs::read(at(&second).join("page")).unwrap(), b"in the first copy");
    assert_eq!(second.source, folder(source));
    assert_eq!(first.from, [folder(source)]);
    assert_eq!(second.from, [folder(source), folder(&at(&first).join("sub"))]);
    let third = fixture.made(&request(), below(&second)).unwrap();
    assert_eq!(
        third.from,
        [&second.from[..], std::slice::from_ref(&second.working)].concat()
    );
    let own = fixture.made(&request(), folder(source)).unwrap();
    assert_eq!(own.from, []);
    let git_of = second.git.as_ref().unwrap();
    assert_eq!(git_of.source_branch.as_ref(), Some(&first.git.as_ref().unwrap().branch));
    assert_eq!(git_of.branch, format!("lever/{}", second.id));

    let staging = fixture.state.join("copies/.preparing-c-other");
    fs::create_dir(&staging).unwrap();
    for (managed, given) in [
        (fixture.root.as_path(), fixture.root.as_path()),
        (&staging, &staging),
        (&at(&first).join("sub"), &at(&first).join("sub")),
        (at(&first), source.as_path()),
    ] {
        let refused = fixture.made(&request(), from(managed, given)).unwrap_err();
        assert!(matches!(refused, ProjectError::Invalid(_)), "{managed:?}: {refused:?}");
    }
    let moved = fixture.root.join("moved");
    let gone = from(at(&first), at(&first));
    fs::rename(at(&first), &moved).unwrap();
    fs::create_dir(at(&first)).unwrap();
    assert!(message(fixture.made(&request(), gone)).contains("replaced"));
}

#[test]
fn a_change_after_a_file_was_read_is_noticed_and_one_that_never_mattered_is_not() {
    type Change = fn(&Path);
    let changes: [(&str, bool, Change); 22] = [
        ("edit", true, |root| put(root, "sub/page", "edited!!")),
        ("rewrite", true, |root| put(root, "sub/page", "original")),
        ("replace", true, |root| {
            put(root, "sub/other", "original");
            fs::rename(root.join("sub/other"), root.join("sub/page")).unwrap();
        }),
        ("delete", true, |root| fs::remove_file(root.join("sub/page")).unwrap()),
        ("new file", true, |root| put(root, "sub/new", "new")),
        ("new folder", true, |root| put(root, "fresh/new", "new")),
        ("tracked again", true, |root| put(root, "gone.log", "back")),
        ("link", true, |root| {
            fs::rename(root.join("sub"), root.join("target/sub")).unwrap();
            symlink("target/sub", root.join("sub")).unwrap();
        }),
        ("rules", true, |root| put(root, ".gitignore", "*.log\nsub\n")),
        ("ignored", false, |root| put(root, "sub/run.log", "log")),
        ("local", false, |root| put(root, "sub/run.tmp", "log")),
        ("generated", false, |root| put(root, "sub/build/out", "out")),
        ("sensitive", false, |root| put(root, "sub/.env", "key")),
        ("passing", false, |root| {
            put(root, "sub/passing", "new");
            fs::remove_file(root.join("sub/passing")).unwrap();
        }),
        ("a link is a file", true, |root| becomes_a_file(root, "sub/alias")),
        ("a hard link is a file", true, |root| becomes_a_file(root, "sub/shared")),
        ("the other hard link is gone", true, |root| {
            fs::remove_file(root.parent().unwrap().join("other")).unwrap();
        }),
        ("a special file is a file", true, |root| {
            becomes_a_file(root, "sub/pipe");
        }),
        ("a bare repository is a file", true, |root| {
            becomes_a_file(root, "sub/bare");
        }),
        ("a bare repository is a folder", true, |root| {
            fs::remove_file(root.join("sub/bare/HEAD")).unwrap();
        }),
        ("an ignored folder is a file", true, |root| {
            becomes_a_file(root, "sub/foo");
        }),
        ("another link", false, |root| {
            symlink("elsewhere", root.join("sub/next")).unwrap();
            fs::rename(root.join("sub/next"), root.join("sub/alias")).unwrap();
        }),
    ];
    for (name, matters, change) in changes {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        put(source, "sub/page", "original");
        put(source, "gone.log", "tracked");
        put(source, ".gitignore", "*.log\nfoo/\n");
        put(source, ".git/info/exclude", "*.tmp\n");
        fixture.commit("first");
        put(source, "target/out", "built");
        put(source, "sub/foo/out", "built");
        symlink("page", source.join("sub/alias")).unwrap();
        put(&fixture.root, "other", "shared");
        fs::hard_link(fixture.root.join("other"), source.join("sub/shared")).unwrap();
        pipe(&source.join("sub/pipe"));
        put(source, "sub/bare/HEAD", "ref: refs/heads/main\n");
        for name in ["objects", "refs"] {
            fs::create_dir(source.join("sub/bare").join(name)).unwrap();
        }
        fs::remove_file(source.join("gone.log")).unwrap();
        let asked = request();
        let mut progress = Progress::new(&asked, None, &fixture.cancel, Instant::now() + TIME_LIMIT);
        let root = open_folder(source).unwrap();
        let from = CopySource::from(folder(source));
        let stage = stage::Stage::new(&fixture.state, "c-one").unwrap();
        git::prepare(
            &root,
            &from,
            &Default::default(),
            &stage.directory,
            "c-one",
            &mut progress,
        )
        .unwrap();
        seen::confirm(&root, &progress).unwrap();
        change(source);
        let result = seen::confirm(&root, &progress);
        let noticed = matches!(result, Err(ProjectError::SourceChanged(_)));
        assert_eq!((noticed, result.is_ok()), (matters, !matters), "{name}: {result:?}");
    }
}

const TURN: &str = "part-0/turn";

fn names_in(folder: &Path) -> impl Iterator<Item = String> {
    let found = fs::read_dir(folder).into_iter().flatten().flatten();
    found.filter_map(|entry| entry.file_name().into_string().ok())
}

fn copy_while_it_changes(
    repository: bool,
    max_tries: usize,
    once: Option<(usize, usize)>,
) -> (Result<ProjectCopy>, usize, String) {
    let fixture = if repository {
        Fixture::repository()
    } else {
        Fixture::new()
    };
    let source = &fixture.source;
    for n in 0..200 {
        put(source, format!("part-{}/{n}", n % 5), "page");
    }
    put(source, ".gitignore", "turn/\n");
    put(&fixture.root, "linked", "linked");
    let change = |n: usize| {
        let next = fixture.root.join("next");
        for name in ["page", TURN, "part-4/199"] {
            match n % 8 {
                1 if name == TURN => symlink("page", &next).unwrap(),
                3 if name == TURN => fs::hard_link(fixture.root.join("linked"), &next).unwrap(),
                5 if name == TURN => pipe(&next),
                7 if name == TURN => fs::create_dir(&next).unwrap(),
                _ => fs::write(&next, n.to_string()).unwrap(),
            }
            if name == TURN && n > 0 {
                fs::rename(source.join(name), fixture.root.join(format!("turn-{}", (n - 1) % 8))).unwrap();
            }
            fs::rename(&next, source.join(name)).unwrap();
        }
    };
    change(0);
    if repository {
        fixture.commit("first");
    }
    let mut n = 0;
    if let Some((kind, _)) = once {
        n = kind;
        change(n);
    }
    let copies = fixture.state.join("copies");
    let done = AtomicBool::new(false);
    let mut tries = BTreeSet::new();
    let result = std::thread::scope(|scope| {
        let result = scope.spawn(|| {
            let result = fixture.made(&request(), delegate(source));
            done.store(true, Ordering::Relaxed);
            result
        });
        while !done.load(Ordering::Relaxed) {
            let mut parts = 0;
            for name in names_in(&copies) {
                if let Some((_, id)) = name.strip_prefix('.').and_then(|name| name.split_once('-')) {
                    tries.insert(id.to_owned());
                    parts = names_in(&copies.join(&name))
                        .filter(|name| name.starts_with("part-"))
                        .count();
                }
            }
            let changes = match once {
                Some((kind, after)) => n == kind && parts >= after,
                None => (1..max_tries).contains(&tries.len()),
            };
            if changes {
                n += 1;
                change(n);
            }
        }
        result.join().unwrap()
    });
    if let Ok(copy) = &result {
        let number = |name: &str| {
            fs::read_to_string(at(copy).join(name))
                .unwrap()
                .parse::<usize>()
                .unwrap()
        };
        let (first, last) = (number("page"), number("part-4/199"));
        assert!(first == last || first == last + 1, "{first} and {last}");
        let turn = fs::read_to_string(at(copy).join(TURN)).ok();
        let turn = turn.map(|text| text.parse::<usize>().unwrap());
        let turned = |n: usize| (n % 2 == 0).then_some(n);
        assert!(
            turn == turned(first) || first != last && (turn.is_none() || turn == turned(last)),
            "{first}, {turn:?} and {last}"
        );
        assert_eq!(files(at(copy)).len(), 202 + usize::from(turn.is_some()));
    } else {
        assert_eq!(fs::read_dir(copies).unwrap().count(), 0);
    }
    (result, tries.len(), source.display().to_string())
}

#[test]
fn a_source_that_changes_is_copied_as_it_was_at_one_moment_or_refused_after_three_tries() {
    assert!((0..50).any(|_| {
        let (result, tries, _) = copy_while_it_changes(true, 2, None);
        tries > 1 && result.is_ok()
    }));
    for (kind, parts) in [1, 3, 5, 7]
        .into_iter()
        .flat_map(|kind| (1..=5).map(move |parts| (kind, parts)))
    {
        for repository in [false, true] {
            copy_while_it_changes(repository, usize::MAX, Some((kind, parts)))
                .0
                .unwrap();
        }
    }
    for (repository, end) in [(true, ", or start the copy from a commit."), (false, ".")] {
        let refused = (0..50).find_map(|_| {
            let (result, tries, source) = copy_while_it_changes(repository, usize::MAX, None);
            Some((result.err()?, tries, source))
        });
        let (error, tries, source) = refused.unwrap();
        assert!(matches!(error, ProjectError::SourceChanged(_)), "{error:?}");
        assert_eq!(
            error.message(),
            format!("Files in {source} kept changing while Lever copied them. Try again when that work ends{end}")
        );
        assert!((1..=TRIES).contains(&tries));
    }
}

#[test]
fn retention_comparison_keeps_the_rest_of_the_patch_when_git_cannot_read_a_path() {
    let fixture = Fixture::repository();
    for name in ["a", "b", "dir/x", "z"] {
        put(&fixture.source, name, "old");
    }
    fixture.commit("first");
    let copy = fixture.given();
    let path = at(&copy);
    for name in ["a", "newfile", "z"] {
        put(path, name, format!("revised {name}"));
    }
    let show = || {
        let result = in_repository("sh", path, None)
            .args(["-c", SHOW_CHANGES])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{said}");
        let diff = String::from_utf8(result.stdout).unwrap();
        for name in ["a", "newfile", "z"] {
            assert!(diff.contains(&format!("+revised {name}")), "{diff}");
        }
        assert!(!diff.contains("dir/x"), "{diff}");
        (diff, said.into_owned())
    };
    for name in ["b", "dir"] {
        let file = path.join(name);
        let permissions = file.metadata().unwrap().permissions();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = fs::File::open(path.join("b")).is_err() || fs::read_dir(path.join("dir")).is_err();
        let (_, said) = show();
        fs::set_permissions(&file, permissions).unwrap();
        assert!(!unreadable || said.contains(name), "{said}");
    }
    fs::remove_file(path.join("b")).unwrap();
    pipe(&path.join("b"));
    let (_, said) = show();
    assert!(said.contains("b"), "{said}");
    fs::remove_file(path.join("b")).unwrap();
    put(path, "b", "old");
    let nested = path.join("another");
    put(&nested, "page", "work");
    git(&nested, &["init", "-q"]);
    git(&nested, &["add", "page"]);
    git(&nested, &["commit", "-q", "-m", "Inside"]);
    put(&nested, "page", "work");
    let index = nested.join(".git/index");
    let before = fs::read(&index).unwrap();
    assert!(show().0.contains("another"));
    assert_eq!(fs::read(&index).unwrap(), before);
    fs::write(&index, "damaged").unwrap();
    assert!(show().0.contains("another"));
    assert_eq!(fs::read(index).unwrap(), b"damaged");
}

#[test]
fn retention_comparison_with_temporary_files_inside_the_copy_shows_only_real_work() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    let copy = fixture.given();
    let path = at(&copy);
    let tmp = path.join("temporary files");
    fs::create_dir(&tmp).unwrap();
    let show = || {
        let result = in_repository("sh", path, None)
            .env("TMPDIR", &tmp)
            .args(["-c", SHOW_CHANGES])
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(show(), "");
    put(&tmp, "neighbor", "my notes");
    let diff = show();
    assert!(diff.contains("+my notes"), "{diff}");
    assert_eq!(diff.matches("diff --git ").count(), 1, "{diff}");
    assert_eq!(fs::read_dir(tmp).unwrap().count(), 1);
}

#[test]
fn retention_review_after_showing_a_diff_finds_no_temporary_index_or_loose_blobs() {
    use crate::project::copies::removal::git_files;

    let fixture = Fixture::repository();
    put(&fixture.source, "kept", "already in the object store");
    put(&fixture.source, "kept.log", "one\r\ntwo\r\n");
    put(&fixture.source, "draft.log", "one\r\ntwo\r\n");
    fixture.commit("first");
    put(&fixture.source, "draft.log", "one\r\ntwo\r\nmore\n");
    let copy = fixture.given();
    let path = at(&copy);
    assert_ne!(
        git(path, &["show", "HEAD:draft.log"]),
        git(path, &["show", "lever-start:draft.log"])
    );
    put(path, "page", "revised");
    put(path, "next", "new page");
    put(path, "duplicate", "already in the object store");
    put(path, ".git/info/attributes", "* text=auto\n");
    let original = git_files(&copy.working).unwrap();
    let tmp = fixture.root.join("temporary files");
    fs::create_dir(&tmp).unwrap();
    let show = || {
        in_repository("sh", path, None)
            .env("TMPDIR", &tmp)
            .args(["-c", SHOW_CHANGES])
            .output()
            .unwrap()
    };
    let shown = show();
    assert!(shown.status.success(), "{}", String::from_utf8_lossy(&shown.stderr));
    let diff = String::from_utf8(shown.stdout).unwrap();
    assert!(diff.contains("+revised") && diff.contains("+new page"), "{diff}");
    assert!(!diff.contains("kept.log") && !diff.contains("draft.log"), "{diff}");
    assert_eq!(git_files(&copy.working).unwrap(), original);
    assert!(fs::read_dir(&tmp).unwrap().next().is_none());
    let nested = path.join("another");
    fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    let partial = show();
    let diff = String::from_utf8(partial.stdout).unwrap();
    assert!(partial.status.success());
    assert!(String::from_utf8_lossy(&partial.stderr).contains("error: 'another/'"));
    assert!(diff.contains("+revised") && diff.contains("+new page"), "{diff}");
    assert!(!diff.contains("another") && !diff.contains("kept.log"), "{diff}");
    assert_eq!(git_files(&copy.working).unwrap(), original);
    git(path, &["update-ref", "-d", "refs/lever-start"]);
    let missing = git_files(&copy.working).unwrap();
    assert!(!show().status.success());
    assert_eq!(git_files(&copy.working).unwrap(), missing);
    assert!(fs::read_dir(tmp).unwrap().next().is_none());
}

#[test]
fn a_file_stored_with_other_line_ends_than_the_rules_ask_for_is_not_shown_as_changed() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "note.txt", "one\r\ntwo\r\n");
    put(source, "odd.txt", "\0\r\n");
    put(source, "image", "\0\r\n");
    fixture.commit("first");
    put(source, ".git/info/attributes", "*.txt text\n");
    let copy = fixture.given();
    assert_eq!(changed_in(at(&copy), None), BTreeMap::new());
    let changed = git(at(&copy), &["diff", "--name-only", "HEAD", "lever-start"]);
    assert_eq!(changed, "note.txt\nodd.txt");
    assert_eq!(files(at(&copy)), files(source));
}

#[test]
fn a_file_that_the_projects_own_git_settings_convert_is_not_shown_as_changed() {
    let utf16 = |text: &str| -> Vec<u8> {
        [0xfeff]
            .into_iter()
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect()
    };
    let rules = "*.enc filter=own\n*.txt ident\n*.rc text working-tree-encoding=UTF-16LE-BOM";
    for place in [".gitattributes", ".git/info/attributes"] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        put(source, "stamped.txt", "$Id: earlier $\n");
        fixture.commit("first");
        put(source, place, rules);
        git(source, &["config", "filter.own.clean", "tr nN Nn"]);
        git(source, &["config", "filter.own.required", "true"]);
        put(source, "kept.enc", "one\r\nnine\r\n");
        put(source, "edited.enc", "one\n");
        put(source, "text.rc", utf16("one\r\ntwo\r\n"));
        if place == ".gitattributes" {
            git(source, &["add", place]);
        }
        git(source, &["add", "kept.enc", "edited.enc", "text.rc"]);
        git(source, &["commit", "-q", "-m", "second"]);
        assert_eq!(git(source, &["show", "HEAD:text.rc"]), "one\ntwo");
        assert_eq!(git(source, &["show", "HEAD:edited.enc"]), "oNe");
        for start in [CopyStart::Current, CopyStart::Revision("HEAD".into())] {
            let clean = start != CopyStart::Current;
            let copy = fixture
                .made(&CreateProjectCopy { start, ..request() }, delegate(source))
                .unwrap();
            let path = at(&copy);
            if !clean {
                assert_eq!(files(path), files(source));
            }
            assert_eq!(changed_in(path, None), BTreeMap::new(), "{place} {clean}");
            let words = |text: &str| if clean { text.as_bytes().to_vec() } else { utf16(text) };
            put(path, "text.rc", words("one\nthree\n"));
            put(path, "new.rc", words("new\n"));
            put(path, "edited.enc", "two\n");
            let shown = [("edited.enc", 'M'), ("new.rc", 'A'), ("text.rc", 'M')];
            assert_eq!(
                changed_in(path, None),
                shown.map(|(name, how)| (name.into(), how)).into()
            );
        }
    }
}

#[test]
fn partial_and_sparse_clones_are_copied_whole_or_not_at_all_and_never_fetch() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "in/page", "first");
    put(source, "out/page", "out");
    put(source, "secrets/key", "committed");
    let first = fixture.commit("first");
    put(source, "in/page", "second");
    fixture.commit("second");
    git(source, &["config", "uploadpack.allowFilter", "true"]);
    let clone = |name: &str, how: &[&str]| {
        let path = fixture.root.join(name);
        let from = format!("file://{}", source.display());
        let args: Vec<_> = [&["clone", "-q"], how, &[from.as_str(), path.to_str().unwrap()]].concat();
        git(&fixture.root, &args);
        path
    };
    let partial = clone("partial", &["--filter=blob:none"]);
    let packs = || fs::read_dir(partial.join(".git/objects/pack")).unwrap().count();
    let before = packs();
    let copy = fixture.made(&request(), delegate(&partial)).unwrap();
    assert_eq!(files(at(&copy)), files(&partial));
    let mut asked = request();
    asked.compare_with = Some(first.clone());
    let said = message(fixture.made(&asked, delegate(&partial)));
    assert!(said.contains("does not have every file"), "{said}");
    let shallow = clone("shallow", &["--depth=1"]);
    let said = message(fixture.made(&asked, delegate(&shallow)));
    assert!(said.contains("Fetch it or leave out compare_with"), "{said}");
    let copy = fixture.made(&request(), delegate(&shallow)).unwrap();
    git(at(&copy), &["fsck", "--no-dangling"]);
    assert_eq!(packs(), before);

    let clean = CreateProjectCopy {
        start: CopyStart::Revision("HEAD".into()),
        ..request()
    };
    for index in ["--no-sparse-index", "--sparse-index"] {
        let sparse = clone(index.trim_matches('-'), &["--no-checkout"]);
        git(&sparse, &["sparse-checkout", "set", index, "in"]);
        git(&sparse, &["checkout", "-q", "main"]);
        assert!(!sparse.join("out").exists());
        fixture.made(&request(), delegate(&sparse)).unwrap_err();
        let copy = fixture.made(&clean, delegate(&sparse)).unwrap();
        assert_eq!(files(at(&copy)), files(source));
        let mut limited = delegate(&sparse);
        let task = limited.task.as_mut().unwrap();
        (task.acts_freely, task.settings.loads) = (false, &["in"]);
        put(&sparse, "in/mine", "mine");
        put(&sparse, ".git/info/exclude", "/in/mine\n");
        match fixture.made(&clean, limited) {
            Ok(copy) => {
                assert_eq!(named(&copy, CopyExclusion::Ignored), ["in/mine"]);
                assert_eq!(index, "--no-sparse-index");
            }
            Err(error) => {
                assert!(error.message().contains("in/mine is only in"), "{error:?}");
                assert_eq!(index, "--sparse-index");
            }
        }
    }
    let copies: Vec<_> = fs::read_dir(fixture.state.join("copies")).unwrap().collect();
    assert_eq!(copies.len(), 5);
}

#[test]
fn a_nested_repository_a_submodule_and_a_link_never_reach_a_delegates_copy() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let first = fixture.commit("first");
    put(&fixture.root, "outside/note", "private");
    symlink("../outside", source.join("link")).unwrap();
    symlink("page", source.join("alias")).unwrap();
    git(
        source,
        &["update-index", "--add", "--cacheinfo", &format!("160000,{first},build")],
    );
    git(source, &["add", "link", "alias"]);
    git(source, &["commit", "-q", "-m", "links"]);
    let head = git(source, &["rev-parse", "HEAD"]);
    put(source, "build/note", "of the submodule");
    git(&fixture.root, &["clone", "-q", "source", "source/nested"]);
    for start in [CopyStart::Current, CopyStart::Revision("HEAD".into())] {
        let mut asked = request();
        asked.start = start;
        asked.compare_with = Some(head.clone());
        let copy = fixture.made(&asked, delegate(source)).unwrap();
        let mut found = files(at(&copy));
        found.remove(Path::new("nested/page"));
        assert_eq!(found.keys().collect::<Vec<_>>(), [Path::new("page")]);
        assert_eq!(named(&copy, CopyExclusion::Submodule), ["build"]);
        assert_eq!(named(&copy, CopyExclusion::Link)[..2], ["alias", "link"]);
        assert_eq!(changed_in(at(&copy), None), BTreeMap::new());
        let git_of = copy.git.unwrap();
        assert_ne!(git_of.base_revision, git_of.source_revision);
        assert_ne!(git_of.compared.unwrap().revision, head);
    }
}

#[test]
fn a_repository_without_a_commit_still_shows_only_what_a_delegate_changed() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, "staged", "staged");
    put(source, ".env", "private");
    git(source, &["add", "-f", "staged", ".env"]);
    let copy = fixture.given();
    assert_eq!(
        files(at(&copy)).keys().collect::<Vec<_>>(),
        [Path::new("page"), Path::new("staged")]
    );
    assert_eq!(git(at(&copy), &["rev-list", "--count", "lever-start"]), "1");
    assert_eq!(changed_in(at(&copy), None), BTreeMap::new());
    put(at(&copy), "page", "by the child");
    assert_eq!(changed_in(at(&copy), None), BTreeMap::from([("page".into(), 'M')]));
    git(at(&copy), &["commit", "-q", "-a", "-m", "by the child"]);
    assert_eq!(changed_in(at(&copy), None), BTreeMap::from([("page".into(), 'M')]));
}

#[test]
fn a_delegates_copy_that_does_not_fit_on_the_disk_leaves_nothing() {
    const HERE: &str = "CROWBAR_LEVER_TEST_SMALL_COPY";
    let Some(done) = std::env::var_os(HERE) else {
        let apart = ["--user", "--map-root-user", "--mount"];
        let allowed = Command::new("unshare").args(apart).arg("true").status();
        if !allowed.is_ok_and(|status| status.success()) {
            eprintln!("skipped: this system lets no one mount a small disk without root");
            return;
        }
        let fixture = Fixture::new();
        let done = fixture.root.join("done");
        let ended = Command::new("unshare")
            .args(apart)
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(std::thread::current().name().unwrap())
            .env(HERE, &done)
            .output()
            .unwrap();
        assert!(done.exists(), "{}", String::from_utf8_lossy(&ended.stderr));
        return;
    };
    let fixture = Fixture::repository();
    let source = &fixture.source;
    fixture.commit("first");
    let noise: Vec<u8> = (0..3_u32 << 16)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    let copies = fixture.state.join("copies");
    fs::create_dir(&copies).unwrap();
    let mounted = Command::new("mount")
        .args(["-t", "tmpfs", "-o", "size=1200k,mode=700", "tmpfs"])
        .arg(&copies)
        .status();
    assert!(mounted.unwrap().success());
    fixture.given();
    fs::write(source.join("large"), &noise).unwrap();
    fixture.made(&request(), folder(source)).unwrap();
    for made in fs::read_dir(&copies).unwrap() {
        fs::remove_dir_all(made.unwrap().path()).unwrap();
    }
    assert_eq!(message(fixture.made(&request(), delegate(source))), NO_SPACE);
    assert_eq!(fs::read_dir(&copies).unwrap().count(), 0);
    assert_eq!(fs::read(source.join("large")).unwrap(), noise);
    fs::write(done, "").unwrap();
}
