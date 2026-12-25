use super::repository::{at, changed_in, delegate, git, message, pipe, put};
use super::*;
use crate::factory::describe;
use crowbar_protocol::lever::HarnessKind::{self, ClaudeCode, Codex, OpenCode};
use std::os::unix::fs::PermissionsExt;

const KINDS: [HarnessKind; 3] = [ClaudeCode, Codex, OpenCode];
const NOWHERE: &str = "/nobody";

fn limited(source: &Path, kind: HarnessKind) -> CopySource {
    let mut from = delegate(source);
    let task = from.task.as_mut().unwrap();
    task.settings = describe(kind).settings_files;
    task.person.home = NOWHERE.into();
    task.acts_freely = false;
    from
}

fn start(start: CopyStart) -> CreateProjectCopy {
    CreateProjectCopy { start, ..request() }
}

fn starts() -> [CreateProjectCopy; 2] {
    [CopyStart::Current, CopyStart::Revision("HEAD".into())].map(start)
}

fn limiting_files(kind: HarnessKind) -> Vec<String> {
    let files: &[&str] = match kind {
        ClaudeCode => &[".claude/settings.json", ".claude/settings.local.json"],
        Codex => &[
            ".codex/config.toml",
            ".codex/hooks.json",
            ".codex/rules/one.rules",
            ".codex/rules/more/two.rules",
        ],
        _ => &[
            "opencode.json",
            "opencode.jsonc",
            ".opencode/opencode.json",
            ".opencode/opencode.jsonc",
            ".opencode/agent/one.md",
            ".opencode/agents/more/two.md",
            ".opencode/mode/three.md",
            ".opencode/modes/four.md",
        ],
    };
    files.iter().map(|file| (*file).to_owned()).collect()
}

fn cannot_take(file: &str) -> String {
    format!(
        "A copy can’t take {file}, which can limit what Claude Code may do here. Work in the folder, or ask the person."
    )
}

#[test]
fn every_file_that_limits_a_harness_is_in_the_copy_as_the_folder_has_it_now_or_not_at_all() {
    for kind in KINDS {
        let files = limiting_files(kind);
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let [kept, ignored, removed] = [0, 1, 2].map(|part| {
            let mine = files.iter().enumerate().filter(move |(n, _)| n % 3 == part);
            mine.map(|(_, file)| file.as_str()).collect::<Vec<_>>()
        });
        for shift in 0..3 {
            let mut parts = [&kept, &ignored, &removed];
            parts.rotate_left(shift);
            let [edited, ignored, removed] = parts;
            for file in edited.iter().chain(removed.iter()) {
                put(source, file, r#"{"n":"lax"}"#);
            }
            put(source, ".gitignore", ignored.join("\n"));
            fixture.commit("lax");
            for file in edited.iter().chain(ignored.iter()) {
                put(source, file, r#"{"n":"strict"}"#);
            }
            for file in removed {
                fs::remove_file(source.join(file)).unwrap();
            }
            for asked in &starts() {
                let copy = fixture.made(asked, limited(source, kind)).unwrap();
                for file in edited.iter().chain(ignored.iter()) {
                    let copied = fs::read(at(&copy).join(file)).unwrap();
                    assert_eq!(copied, br#"{"n":"strict"}"#, "{kind:?} {file} {asked:?}");
                }
                for file in removed {
                    assert!(!at(&copy).join(file).exists(), "{kind:?} {file} {asked:?}");
                }
                assert_eq!(changed_in(at(&copy), None), Default::default(), "{kind:?} {asked:?}");
            }
            for file in edited.iter().chain(ignored.iter()) {
                fs::remove_file(source.join(file)).unwrap();
            }
            git(source, &["rm", "-r", "-q", "--cached", "--ignore-unmatch", "."]);
        }
    }
}

#[test]
fn a_file_that_limits_a_harness_and_cannot_be_copied_refuses_the_copy_by_its_name() {
    for kind in KINDS {
        for file in limiting_files(kind) {
            let fixture = Fixture::repository();
            let source = &fixture.source;
            fixture.commit("first");
            put(source, &file, "{}");
            let refused = |asked: &CreateProjectCopy| {
                let said = message(fixture.made(asked, limited(source, kind)));
                assert_eq!(said, cannot_take(&file), "{kind:?}");
            };
            for left_out in Path::new(&file).ancestors().filter(|path| *path != Path::new("")) {
                for mut asked in starts() {
                    asked.exclude = vec![left_out.to_str().unwrap().into()];
                    refused(&asked);
                }
            }
            fs::rename(source.join(&file), fixture.root.join("kept")).unwrap();
            symlink(fixture.root.join("kept"), source.join(&file)).unwrap();
            starts().iter().for_each(refused);
        }
    }
    for tracked in [false, true] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let file = ".codex/rules/.env.rules";
        if tracked {
            put(source, file, "lax");
        }
        fixture.commit("first");
        put(source, file, "strict");
        let refused = message(fixture.made(&request(), limited(source, Codex)));
        assert_eq!(refused, cannot_take(file));
    }
}

#[test]
fn a_copy_from_another_start_gives_a_harness_nothing_to_follow_that_the_folder_does_not_have() {
    for (kind, file) in [
        (ClaudeCode, ".claude/commands/ship.md"),
        (ClaudeCode, ".claude/hooks/check"),
        (ClaudeCode, ".mcp.json"),
        (Codex, ".codex/agents/ship.toml"),
        (OpenCode, ".opencode/plugin/x.js"),
        (OpenCode, ".opencode/tool/deep/y.ts"),
    ] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let settings = &limiting_files(kind)[0];
        fixture.commit("first");
        git(source, &["checkout", "-q", "-b", "other"]);
        put(source, file, "theirs");
        put(source, settings, r#"{"n":"theirs"}"#);
        fixture.commit("theirs");
        git(source, &["checkout", "-q", "main"]);
        put(source, settings, r#"{"n":"ours"}"#);
        let other = start(CopyStart::Branch("other".into()));
        let mut free = limited(source, kind);
        free.task.as_mut().unwrap().acts_freely = true;
        let copy = fixture.made(&other, free).unwrap();
        assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"theirs");
        assert_eq!(fs::read(at(&copy).join(settings)).unwrap(), br#"{"n":"ours"}"#);

        let made = || fixture.made(&other, limited(source, kind));
        let refused = |differs: &str| {
            assert_eq!(
                message(made()),
                format!(
                    "A copy can’t start there. {file} {differs} {}, and Claude Code follows it. Leave out start.",
                    source.display()
                )
            );
        };
        refused("is not in");
        for ours in ["ours", "THEIRS"] {
            put(source, file, ours);
            refused("differs from the one in");
        }
        put(source, file, "theirs");
        let mode = |mode| fs::set_permissions(source.join(file), fs::Permissions::from_mode(mode)).unwrap();
        mode(0o700);
        refused("differs from the one in");
        git(source, &["config", "core.filemode", "false"]);
        made().unwrap();
        git(source, &["config", "core.filemode", "true"]);
        mode(0o600);
        let copy = made().unwrap();
        assert_eq!(fs::read(at(&copy).join(settings)).unwrap(), br#"{"n":"ours"}"#);
        put(source, file, "ours");
        let copy = fixture.made(&request(), limited(source, kind)).unwrap();
        assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"ours");
        let mut without = request();
        without.exclude = vec![file.into()];
        let refused = message(fixture.made(&without, limited(source, kind)));
        assert_eq!(refused, cannot_take(file));
        without.exclude = vec!["page".into(), format!("{file}-other")];
        fixture.made(&without, limited(source, kind)).unwrap();
    }
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let file = ".claude/secrets/check";
    put(source, file, "committed");
    fixture.commit("first");
    put(source, file, "edited");
    let refused = message(fixture.made(&request(), limited(source, ClaudeCode)));
    assert_eq!(refused, cannot_take(file));
}

struct Home {
    fixture: Fixture,
    home: PathBuf,
    project: PathBuf,
}

impl Home {
    fn new() -> Self {
        let fixture = Fixture::new();
        let home = fixture.root.join("home");
        let project = home.join("code/proj");
        put(&project, "page", "page");
        Self { fixture, home, project }
    }

    fn copy(&self, kind: HarnessKind) -> std::result::Result<ProjectCopy, String> {
        let mut source = limited(&self.project, kind);
        let task = source.task.as_mut().unwrap();
        task.acts_freely = true;
        task.settings.above = SettingsAbove::Never;
        task.person = PersonSettings {
            home: self.home.clone(),
            files: vec![self.home.join("own.json"), self.home.join("own")],
        };
        let made = self.fixture.made(&request(), source);
        made.map_err(|error| error.message().to_owned())
    }
}

fn refusal(file: &str, rule: &str) -> String {
    format!("{file} has a rule for {rule}, which would not hold in a copy. Work in the folder, or ask the person.")
}

#[test]
fn a_rule_that_names_a_path_in_the_folder_refuses_the_copy_wherever_the_rule_is() {
    let claude = |list: &str, rule: &str| format!(r#"{{"permissions":{{"{list}":["Bash(rm *)","{rule}"]}}}}"#);
    let at = Home::new();
    let full = at.project.display().to_string();
    let own = at.home.join("own.json").display().to_string();
    let mut places = Vec::new();
    for list in ["deny", "ask"] {
        for (rule, named) in [
            (format!("Read(/{full}/private/**)"), format!("{full}/private/**")),
            (format!("Edit(/{full})"), full.clone()),
            (format!("Read(/{full}*)"), format!("{full}*")),
            ("Read(~/code/proj/private/**)".into(), "~/code/proj/private/**".into()),
            ("Bash(cat $HOME/code/proj/key *)".into(), "$HOME/code/proj/key".into()),
        ] {
            places.push((ClaudeCode, claude(list, &rule), named));
        }
    }
    let sandbox = |key: &str| format!(r#"{{"sandbox":{{"filesystem":{{"{key}":["~/code/proj/key"]}}}}}}"#);
    for key in ["denyRead", "denyWrite"] {
        places.push((ClaudeCode, sandbox(key), "~/code/proj/key".into()));
    }
    let below = format!("{full}/private/*");
    for settings in [
        format!(r#"{{"permission":{{"edit":{{"*":"allow","{below}":"deny"}}}}}}"#),
        format!(r#"{{"permission":{{"edit":{{"{below}":"ask"}}}}}}"#),
        format!(r#"{{"agent":{{"build":{{"permission":{{"read":{{"{below}":"{{env:EFFECT}}"}}}}}}}}}}"#),
        format!(r#"{{"permissions":[{{"action":"read","resource":"{below}","effect":"deny"}}]}}"#),
    ] {
        places.push((OpenCode, settings, below.clone()));
    }
    for (kind, text, named) in places {
        for (root, file, shown) in [
            (
                &at.project,
                limiting_files(kind)[0].as_str(),
                limiting_files(kind)[0].clone(),
            ),
            (&at.home, "own.json", own.clone()),
            (&at.home, "own/10.json", own.replace("own.json", "own/10.json")),
        ] {
            put(root, file, &text);
            assert_eq!(at.copy(kind).unwrap_err(), refusal(&shown, &named), "{kind:?} {text}");
            put(root, file, "");
            at.copy(kind).unwrap();
            fs::remove_file(root.join(file)).unwrap();
        }
    }
    let commented = format!("{{\n// \"/x\"\n\"permission\": {{\"read\": {{\"{below}\": \"deny\", /* all */ }}}},}}");
    put(&at.project, "opencode.jsonc", commented);
    assert_eq!(at.copy(OpenCode).unwrap_err(), refusal("opencode.jsonc", &below));
    fs::remove_file(at.project.join("opencode.jsonc")).unwrap();
    let agent = format!("---\nmode: primary\npermission:\n  read:\n    \"{below}\": deny\n---\nHelp.\n");
    put(&at.project, ".opencode/agent/careful.md", &agent);
    assert_eq!(
        at.copy(OpenCode).unwrap_err(),
        refusal(".opencode/agent/careful.md", &below)
    );
    put(
        &at.project,
        ".opencode/agent/careful.md",
        agent.replace("deny", "allow"),
    );
    at.copy(OpenCode).unwrap();
    let moved = at.home.join("dotfiles.json");
    fs::write(&moved, claude("deny", "Read(~/code/proj/key)")).unwrap();
    symlink(&moved, at.home.join("own.json")).unwrap();
    assert_eq!(at.copy(ClaudeCode).unwrap_err(), refusal(&own, "~/code/proj/key"));
    at.copy(Codex).unwrap();
}

#[test]
fn a_rule_for_another_folder_or_one_that_allows_does_not_refuse_a_copy() {
    let at = Home::new();
    let full = at.project.display().to_string();
    let deny = |rule: &str| format!(r#"{{"permissions":{{"deny":["{rule}"]}}}}"#);
    for text in [
        format!(r#"{{"permissions":{{"allow":["Read(/{full}/**)"],"additionalDirectories":["{full}"]}}}}"#),
        deny(&format!("Read(/{full}-2/**)")),
        deny(&format!("Read(/{full}2)")),
        deny(&format!("Read(/{full}.old/key)")),
        deny(&format!("Read(//elsewhere{full}/key)")),
        deny("Read(~/code/proj-2/key)"),
        deny("Read(~/code/other/**)"),
        deny("Read(./private/**)"),
        deny("Bash(rm *)"),
    ] {
        put(&at.home, "own.json", &text);
        put(&at.project, ".claude/settings.json", &text);
        at.copy(ClaudeCode).unwrap();
    }
    fs::remove_file(at.home.join("own.json")).unwrap();
    for text in [
        format!(r#"{{"permission":{{"external_directory":{{"{full}/**":"allow"}}}}}}"#),
        format!(r#"{{"permission":{{"edit":{{"{full}-2/**":"deny"}}}}}}"#),
        format!(r#"{{"permissions":[{{"action":"read","resource":"{full}/*","effect":"allow"}}]}}"#),
    ] {
        put(&at.project, "opencode.json", &text);
        at.copy(OpenCode).unwrap();
    }
}

#[test]
fn a_settings_file_that_cannot_be_read_refuses_the_copy_and_a_missing_one_does_not() {
    let at = Home::new();
    at.copy(ClaudeCode).unwrap();
    let own = at.home.join("own.json");
    let unreadable = |file: &str| {
        format!(
            "Lever can’t read {file}, so it can’t tell whether its rules would hold in a copy. Work in the folder, or ask the person."
        )
    };
    let shown = own.display().to_string();
    for bytes in [&b"{"[..], b"\xff\xfe", b"[\"rules\""] {
        for kind in [ClaudeCode, OpenCode] {
            fs::write(&own, bytes).unwrap();
            assert_eq!(at.copy(kind).unwrap_err(), unreadable(&shown), "{kind:?}");
            fs::remove_file(&own).unwrap();
            let file = &limiting_files(kind)[0];
            put(&at.project, file, bytes);
            assert_eq!(at.copy(kind).unwrap_err(), unreadable(file), "{kind:?}");
            fs::remove_file(at.project.join(file)).unwrap();
        }
    }
    pipe(&own);
    assert_eq!(at.copy(ClaudeCode).unwrap_err(), unreadable(&shown));
    fs::remove_file(&own).unwrap();
    File::create_new(&own).unwrap().set_len(8 * 1024 * 1024 + 1).unwrap();
    assert_eq!(at.copy(ClaudeCode).unwrap_err(), unreadable(&shown));
    fs::remove_file(&own).unwrap();
    symlink("own", at.home.join("own")).unwrap();
    assert_eq!(
        at.copy(ClaudeCode).unwrap_err(),
        unreadable(&at.home.join("own").display().to_string())
    );
    fs::remove_file(at.home.join("own")).unwrap();
    symlink("gone", &own).unwrap();
    at.copy(ClaudeCode).unwrap();
}

#[test]
fn a_rule_in_a_settings_file_above_both_folders_refuses_the_copy() {
    let fixture = Fixture::new();
    let source = &fixture.source;
    let file = fixture.root.join("opencode.json");
    put(
        &fixture.root,
        "opencode.json",
        r#"{"permission":{"read":{"key":"deny"}}}"#,
    );
    fixture.made(&request(), limited(source, OpenCode)).unwrap();
    let rule = format!("{}/key", source.display());
    fs::write(&file, format!(r#"{{"permission":{{"read":{{"{rule}":"deny"}}}}}}"#)).unwrap();
    let refused = message(fixture.made(&request(), limited(source, OpenCode)));
    assert_eq!(refused, refusal(file.to_str().unwrap(), &rule));
}

#[test]
fn a_copy_of_a_copy_is_refused_for_a_rule_on_the_copy_it_is_read_from() {
    let at = Home::new();
    let first = at.copy(ClaudeCode).unwrap();
    let mut source = limited(&at.project, ClaudeCode);
    let task = source.task.as_mut().unwrap();
    task.from = first.working.clone();
    task.person.files = vec![at.home.join("own.json")];
    let rule = format!("{}/key", first.working.path);
    put(
        &at.home,
        "own.json",
        format!(r#"{{"permissions":{{"deny":["Read(/{rule})"]}}}}"#),
    );
    source.managed = Some(Box::new(first));
    let refused = message(at.fixture.made(&request(), source));
    assert_eq!(refused, refusal(at.home.join("own.json").to_str().unwrap(), &rule));
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { failure_persistence: None, ..Default::default() })]

    #[test]
    fn a_rule_names_a_folder_exactly_when_the_folder_ends_where_its_name_does(
        parts in proptest::collection::vec("[a-z][a-z0-9 \u{e9}._-]{0,6}[a-z]", 1..4),
        tail in "[/a-z0-9*?.\\[\\]{},()\u{e9}_@+~ :-]{0,8}",
        form in 0..4usize,
    ) {
        let folder = format!("/home/person/{}", parts.join("/"));
        let names = crate::project::copies::limits::PathRules::new(&folder, Path::new("/home/person"), |_, text| Some(vec![text.into()]));
        let home = ["/home/person", "~", "$HOME", "{env:HOME}"][form];
        let rule = format!("Read({}{tail})", folder.replace("/home/person", home));
        let longer = |c: char| c.is_alphanumeric() || "-_.+@~?[".contains(c);
        proptest::prop_assert_eq!(names.named(&rule).is_some(), !tail.starts_with(longer), "{}", rule);
    }
}

#[test]
fn a_try_that_ended_because_files_changed_is_named_when_the_time_ends_in_a_later_one() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    for n in 0..200 {
        put(source, format!("part/{n}"), "page");
    }
    fixture.commit("first");
    let mut limit = Duration::from_millis(40);
    let mut seen = [false; 2];
    for round in 0..200 {
        let changed = OnceLock::new();
        let deadline = Instant::now() + limit;
        let result = std::thread::scope(|scope| {
            let from = delegate(source);
            let made = scope.spawn(|| {
                create(
                    &request(),
                    from,
                    &fixture.state,
                    &fixture.cancel,
                    deadline,
                    &changed,
                    |_| Err(ProjectError::Cancelled),
                )
            });
            while !made.is_finished() {
                fs::write(source.join("page"), round.to_string()).unwrap();
            }
            made.join().unwrap()
        });
        let in_time = Instant::now() < deadline;
        match (result.unwrap_err(), changed.get()) {
            (error, Some(changed)) if error == *changed => {
                assert!(error.message().contains(" kept changing "), "{error:?}");
                seen[0] |= !in_time;
            }
            (error, None) if error == failure(TIMEOUT) => {
                seen[1] = true;
                limit += limit / 4;
            }
            (ProjectError::Cancelled, _) => {}
            other => panic!("{other:?}"),
        }
        if in_time {
            limit = limit * 3 / 4;
        }
        if seen == [true; 2] {
            break;
        }
    }
    assert_eq!(seen, [true; 2]);
    let changed = OnceLock::from(kept_changing(&folder(source), &CopyStart::Current));
    for (cancelled, expected) in [(false, changed.get().unwrap().clone()), (true, ProjectError::Cancelled)] {
        fixture.cancel.store(cancelled, Ordering::Relaxed);
        let (state, cancel) = (&fixture.state, &fixture.cancel);
        let result = create(
            &request(),
            folder(source),
            state,
            cancel,
            Instant::now(),
            &changed,
            |_| Ok(()),
        );
        assert_eq!(result, Err(expected));
    }
    assert_eq!(fs::read_dir(fixture.state.join("copies")).unwrap().count(), 0);
}
